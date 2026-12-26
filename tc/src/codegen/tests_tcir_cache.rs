//! tc IR mode's per-function object cache: module texts (the key's input) depend only on their
//! own function and inlined dependencies, and the key (tcir_build.rs, the generated build.rs) covers every input.

#[path = "tests_tcir_cache_guards.rs"]
mod guards;

use std::time::{Duration, SystemTime};

use super::tcir::modules;
use super::tcir_build::{
    Cache, Config, CpuCheckSpec, cpu_check_ir, cpu_check_spec, hash128, object_key,
    unchecked_x86_64_features,
};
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
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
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
        cg.finish_ir(d.to_str().unwrap(), &ir, &part, None).unwrap();
        // With the calling convention's number: the runtime refuses another (ir_mode.rs).
        // Default TC_TSO=auto omits software TSO ordering (H56/H57: enabled only with TC_TSO=on).
        let check = format!("runtime::ir_mode_check!({});\n", runtime::exit_kind::ABI);
        let checks = cg.buf.matches(&check).count();
        assert_eq!(checks, n, "{}", cg.buf);
    }
    std::fs::remove_dir_all(&d).unwrap();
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
            .filter(|l| l.starts_with("define dso_local i64 @"))
            .collect::<Vec<_>>();
        assert_eq!(public.len(), 1, "{n}: one public function per module");
        assert!(public[0].starts_with(&format!(
            "define dso_local i64 @{}(",
            n.trim_end_matches(".ll")
        )));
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
    for target in ["aarch64-apple-darwin", "aarch64-unknown-linux-gnu"] {
        let arm = Config::for_target(target, "", String::new());
        assert_eq!(
            arm.opt_args[0],
            super::tcir_build::X86_64_PASSES,
            "{target}"
        );
    }
    for target in ["i686-pc-windows-msvc", "riscv64gc-unknown-linux-gnu"] {
        let other = Config::for_target(target, "", String::new());
        assert_eq!(other.opt_args[0], "-O2", "{target}");
    }
    let wasm = Config::for_target("wasm32-unknown-unknown", "", String::new());
    assert_eq!(wasm.opt_args[0], super::tcir_build::WASM_PASSES);
    assert!(wasm.for_module(b"").is_none());
}

#[test]
fn cargo_features_select_and_key_x86_64_objects() {
    let target = "x86_64-unknown-linux-gnu";
    let build = |features| Config::for_target(target, features, cfg().version);
    let baseline = build("fxsr,sse,sse2");
    assert_eq!(baseline.key(), cfg().key());
    assert!(!baseline.llc_args.iter().any(|s| s.starts_with("-mattr=")));
    assert!(!baseline.llc_args.iter().any(|s| s == "-fp-contract=off"));

    let v2 = build("cmpxchg16b,fxsr,popcnt,sse,sse2,sse3,sse4.1,sse4.2,ssse3");
    let v2_flag = "-mattr=+cx16,+sse3,+ssse3,+sse4.1,+sse4.2,+popcnt";
    assert!(v2.opt_args.iter().any(|s| s == v2_flag));
    assert!(v2.llc_args.iter().any(|s| s == v2_flag));
    assert!(!v2.llc_args.iter().any(|s| s == "-fp-contract=off"));
    assert_ne!(baseline.key(), v2.key());

    let features = "sse,sse2,ssse3,sse3,bmi1,bmi2,lzcnt,popcnt,sse4.2,sse4.1,avx,avx2,f16c,fma,movbe,cmpxchg16b,xsave";
    let tuned = build(features);
    assert!(tuned.opt_args.iter().any(|s| s == "-mcpu=x86-64-v3"));
    assert!(tuned.llc_args.iter().any(|s| s == "-mcpu=x86-64-v3"));
    assert!(tuned.llc_args.iter().any(|s| s == "-fp-contract=off"));
    assert_ne!(baseline.key(), tuned.key());
    assert_ne!(v2.key(), tuned.key());
    assert_ne!(baseline.native_sse().key(), tuned.native_sse().key());
    let reordered =
        build("cmpxchg16b,sse3,ssse3,sse4.1,sse4.2,popcnt,bmi1,bmi2,lzcnt,movbe,avx,avx2,f16c,fma");
    assert_eq!(tuned.key(), reordered.key());

    // Partial AVX2+FMA subset (without full v3) uses explicit -mattr= plus -fp-contract=off.
    let partial = build("sse4.2,avx,avx2,fma,bmi2");
    assert!(
        partial
            .opt_args
            .iter()
            .any(|s| s == "-mattr=+sse4.2,+bmi2,+avx,+avx2,+fma")
    );
    assert!(partial.llc_args.iter().any(|s| s == "-fp-contract=off"));
    assert_ne!(partial.key(), tuned.key());

    // 32-bit IR (including integer inline asm like rep movsl) keeps full x86-64-v3.
    let rep_ir = br#"call { ptr, ptr, i64 } asm sideeffect "rep movsl", "={di},={si},={cx}"(ptr %a, ptr %b, i64 %c)"#;
    assert!(tuned.for_module(rep_ir).is_none());

    // 64-bit modules with legacy non-VEX SSE inline asm strip VEX features to avoid
    // AVX-SSE transition stalls, in both llc and ThinLTO configurations.
    let legacy_sse_ir = br#"%r = call double asm "addsd $2, $0", "=x,0,x"(double %a, double %b)"#;
    let stripped_flag =
        "-mattr=+cx16,+sse3,+ssse3,+sse4.1,+sse4.2,+popcnt,+bmi,+bmi2,+lzcnt,+movbe";
    let legacy_llc = tuned.for_module(legacy_sse_ir).unwrap();
    assert!(legacy_llc.opt_args.iter().any(|s| s == stripped_flag));
    assert!(legacy_llc.llc_args.iter().any(|s| s == stripped_flag));
    assert!(!legacy_llc.llc_args.iter().any(|s| s == "-fp-contract=off"));
    assert_ne!(legacy_llc.key(), tuned.key());

    let mut thin_v3 = tuned.clone();
    thin_v3.enable_thinlto();
    let legacy_thin = thin_v3.for_module(legacy_sse_ir).unwrap();
    assert!(legacy_thin.opt_args.iter().any(|s| s == stripped_flag));
    assert!(legacy_thin.llc_args.is_empty());
    assert_ne!(legacy_thin.key(), thin_v3.key());
    assert!(v2.for_module(legacy_sse_ir).is_none());

    // Apple Silicon ARM64 uses -mcpu=apple-m1 and normalized arm64-apple-macosx triple.
    let darwin = Config::for_target("aarch64-apple-darwin", "", String::new());
    assert!(darwin.opt_args.iter().any(|s| s == "-mcpu=apple-m1"));
    assert!(darwin.llc_args.iter().any(|s| s == "-mcpu=apple-m1"));
    assert!(
        darwin
            .opt_args
            .iter()
            .any(|s| s.starts_with("-mtriple=arm64-apple-macosx"))
    );
    assert_eq!(
        Config::for_target("aarch64-apple-darwin", features, String::new()).key(),
        darwin.key()
    );

    // Linux ARM64 forwards ARM64 features with LLVM spellings in a stable order.
    let arm_base = Config::for_target("aarch64-unknown-linux-gnu", "", String::new());
    let arm_tuned = Config::for_target(
        "aarch64-unknown-linux-gnu",
        "neon,fp16,rcpc2,lse,rcpc,dotprod,crc",
        String::new(),
    );
    let arm_flag = "-mattr=+crc,+lse,+rcpc,+rcpc-immo,+dotprod,+fullfp16";
    assert!(arm_tuned.opt_args.iter().any(|s| s == arm_flag));
    assert!(arm_tuned.llc_args.iter().any(|s| s == arm_flag));
    assert_ne!(arm_base.key(), arm_tuned.key());

    let wasm =
        |features| Config::for_target("wasm32-unknown-unknown", features, String::new()).key();
    assert_eq!(wasm(features), wasm(""));
}

#[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
#[test]
fn x86_64_v3_avoids_fma_contraction_and_uses_v3_isa() {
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

    // Verify tc's own lowered IR for x87 and SSE FP multiply-add emits no `contract`,
    // `fast`, or `fmuladd` flags (so hardware FMA cannot silently change guest rounding).
    // 0x1000: fld dword [eax]; fmul dword [eax+4]; fadd dword [eax+8]; fstp dword [eax]; ret
    let x87_fn = region(
        0x1000,
        &[
            0xd9, 0x00, 0xd8, 0x48, 0x04, 0xd8, 0x40, 0x08, 0xd9, 0x18, 0xc3,
        ],
    );
    // 0x2000: mulss xmm0, xmm1; addss xmm0, xmm2; mulsd xmm0, xmm1; addsd xmm0, xmm2;
    //         mulps xmm0, xmm1; addps xmm0, xmm2; mulpd xmm0, xmm1; addpd xmm0, xmm2; ret
    let sse_fn = region(
        0x2000,
        &[
            0xf3, 0x0f, 0x59, 0xc1, 0xf3, 0x0f, 0x58, 0xc2, 0xf2, 0x0f, 0x59, 0xc1, 0xf2, 0x0f,
            0x58, 0xc2, 0x0f, 0x59, 0xc1, 0x0f, 0x58, 0xc2, 0x66, 0x0f, 0x59, 0xc1, 0x66, 0x0f,
            0x58, 0xc2, 0xc3,
        ],
    );
    let lowered = texts(&[x87_fn, sse_fn]);
    assert!(!lowered.is_empty());
    for (name, ir) in &lowered {
        assert!(
            !ir.contains("contract ") && !ir.contains(" fast ") && !ir.contains("fmuladd"),
            "{name} emitted FMA-contractable IR:\n{ir}"
        );
    }

    let target = "x86_64-unknown-linux-gnu";
    let root = run(Command::new("rustc").args(["--print", "sysroot"]));
    let bin = Path::new(root.trim())
        .join("lib/rustlib")
        .join(target)
        .join("bin");
    if !bin.join("opt").is_file() || !bin.join("llvm-objdump").is_file() {
        eprintln!("x86-64-v3 disassembly test requires rustup llvm-tools");
        return;
    }
    let d = scratch("x86-64-v3");
    let out = d.join("out");
    let ir = d.join("ir");
    fs::create_dir(&out).unwrap();
    fs::create_dir(&ir).unwrap();
    let t1000 = ir.join("t_1000.ll");
    fs::write(
        &t1000,
        r#"
declare double @llvm.fma.f64(double, double, double)
declare double @llvm.fmuladd.f64(double, double, double)
declare double @llvm.roundeven.f64(double)
declare i32 @llvm.cttz.i32(i32, i1)
declare i32 @llvm.ctpop.i32(i32)

define dso_local double @mul_add(double %a, double %b, double %c) {
  %m = fmul double %a, %b
  %r = fadd double %m, %c
  ret double %r
}

define dso_local double @fmuladd_test(double %a, double %b, double %c) {
  %r = call double @llvm.fmuladd.f64(double %a, double %b, double %c)
  ret double %r
}

define dso_local double @explicit_fma(double %a, double %b, double %c) {
  %r = call double @llvm.fma.f64(double %a, double %b, double %c)
  ret double %r
}

define dso_local double @round_test(double %a) {
  %r = call double @llvm.roundeven.f64(double %a)
  ret double %r
}

define dso_local i32 @bitops(i32 %a, i32 %b) {
  %s = lshr i32 %a, %b
  %c = call i32 @llvm.cttz.i32(i32 %s, i1 false)
  %p = call i32 @llvm.ctpop.i32(i32 %a)
  %r = add i32 %c, %p
  ret i32 %r
}

define dso_local i32 @vec_cmp(ptr %px, ptr %py) {
  %vx = load <32 x i8>, ptr %px, align 1
  %vy = load <32 x i8>, ptr %py, align 1
  %eq = icmp eq <32 x i8> %vx, %vy
  %bits = bitcast <32 x i1> %eq to i32
  %cnt = call i32 @llvm.cttz.i32(i32 %bits, i1 false)
  ret i32 %cnt
}
"#,
    )
    .unwrap();
    fs::write(
        ir.join("t_2000.ll"),
        r#"
define dso_local double @legacy_sse(double %a, double %b, double %c) {
  %m = fmul double %a, %b
  %r = call double asm "addsd $2, $0", "=x,0,x"(double %m, double %c)
  ret double %r
}
"#,
    )
    .unwrap();

    // Negative check: prove the test inputs genuinely fuse into vfmadd without `-fp-contract=off`.
    let asm_default = run(Command::new(bin.join("llc"))
        .args(["-O2", "-mcpu=x86-64-v3", "-o", "-"])
        .arg(&t1000));
    let fmuladd_start = asm_default.find("fmuladd_test:").unwrap();
    let fmuladd_end = asm_default[fmuladd_start..]
        .find(".Lfunc_end")
        .map_or(asm_default.len(), |i| fmuladd_start + i);
    assert!(
        asm_default[fmuladd_start..fmuladd_end].contains("vfmadd"),
        "expected @llvm.fmuladd.f64 to fuse without -fp-contract=off:\n{}",
        &asm_default[fmuladd_start..fmuladd_end]
    );
    let asm_fast = run(Command::new(bin.join("llc"))
        .args(["-O2", "-mcpu=x86-64-v3", "-fp-contract=fast", "-o", "-"])
        .arg(&t1000));
    let ma_start = asm_fast.find("mul_add:").unwrap();
    let ma_end = asm_fast[ma_start..]
        .find(".Lfunc_end")
        .map_or(asm_fast.len(), |i| ma_start + i);
    assert!(
        asm_fast[ma_start..ma_end].contains("vfmadd"),
        "expected mul_add to fuse under -fp-contract=fast:\n{}",
        &asm_fast[ma_start..ma_end]
    );

    let script = d.join("build");
    run(Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--edition=2024", "src/codegen/tcir_build.rs", "-o"])
        .arg(&script));

    // Portable default build emits no startup CPU-feature check archive.
    let base_out = run(Command::new(&script)
        .env("CARGO_MANIFEST_DIR", &d)
        .env("CARGO_PKG_NAME", "v3test")
        .env("TARGET", target)
        .env("OUT_DIR", &out)
        .env("TCIR_LLVM_BIN", &bin)
        .env("CARGO_CFG_TARGET_FEATURE", "fxsr,sse,sse2")
        .env("TCIR_CACHE", "0")
        .env("TCIR_LLC_JOBS", "1")
        .env("TCIR_THINLTO", "0")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("TCIR_EXTRA_LLC"));
    assert!(
        !base_out.contains("tcir_cpu_") && !out.join("libtcir_cpu_v3test.a").exists(),
        "portable build must not emit a startup CPU check:\n{base_out}"
    );

    let v3_features = "avx,avx2,bmi1,bmi2,cmpxchg16b,f16c,fma,fxsr,lzcnt,movbe,popcnt,sse,sse2,sse3,sse4.1,sse4.2,ssse3,xsave";
    for thin in [false, true] {
        let mut cmd = Command::new(&script);
        cmd.env("CARGO_MANIFEST_DIR", &d)
            .env("CARGO_PKG_NAME", "v3test")
            .env("TARGET", target)
            .env("OUT_DIR", &out)
            .env("TCIR_LLVM_BIN", &bin)
            .env("CARGO_CFG_TARGET_FEATURE", v3_features)
            .env("TCIR_CACHE", "0")
            .env("TCIR_LLC_JOBS", "1")
            .env("TCIR_THINLTO", if thin { "1" } else { "0" })
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("TCIR_EXTRA_LLC");
        let build_stdout = run(&mut cmd);
        assert!(
            build_stdout.contains("cargo:rustc-link-lib=static:+whole-archive=tcir_cpu_v3test"),
            "v3 build must link startup CPU check (thin={thin}):\n{build_stdout}"
        );
        let dis = run(Command::new(bin.join("llvm-objdump"))
            .args(["-d"])
            .arg(out.join("libtcir_v3test.a")));
        let body = |name: &str| {
            let start = dis
                .find(&format!("<{name}>:"))
                .unwrap_or_else(|| panic!("missing {name} (thin={thin}):\n{dis}"));
            let rest = &dis[start..];
            let end = rest[1..].find("\n\n").map_or(rest.len(), |i| i + 1);
            &rest[..end]
        };
        let ma = body("mul_add");
        assert!(
            ma.contains("vmulsd") && ma.contains("vaddsd") && !ma.contains("vfmadd"),
            "mul_add must not contract FMA (thin={thin}):\n{ma}"
        );
        let fma_off = body("fmuladd_test");
        assert!(
            fma_off.contains("vmulsd") && fma_off.contains("vaddsd") && !fma_off.contains("vfmadd"),
            "fmuladd_test must be suppressed by -fp-contract=off (thin={thin}):\n{fma_off}"
        );
        let ef = body("explicit_fma");
        assert!(
            ef.contains("vfmadd"),
            "explicit @llvm.fma.f64 should use vfmadd (thin={thin}):\n{ef}"
        );
        let rt = body("round_test");
        assert!(
            rt.contains("vroundsd"),
            "roundeven should use vroundsd (thin={thin}):\n{rt}"
        );
        let bo = body("bitops");
        assert!(
            bo.contains("shrx") && bo.contains("tzcnt") && bo.contains("popcnt"),
            "bitops should use BMI1/BMI2/POPCNT (thin={thin}):\n{bo}"
        );
        let vc = body("vec_cmp");
        assert!(
            vc.contains("vpcmpeqb") && vc.contains("vpmovmskb") && vc.contains("vzeroupper"),
            "vec_cmp should use 256-bit AVX2 (thin={thin}):\n{vc}"
        );
        let ls = body("legacy_sse");
        assert!(
            ls.contains("mulsd") && ls.contains("addsd") && !ls.contains("vmulsd"),
            "legacy SSE asm module must stay 128-bit SSE (thin={thin}):\n{ls}"
        );
    }

    // Startup CPU-feature check: baseline x86-64 code only (no VEX/BMI/POPCNT/SSE4),
    // passes on a v3 host (including multi-crate linking with no duplicate symbols), and
    // exits cleanly with status 1 + clear message (not SIGILL) when a required feature is absent.
    let cpu_lib = out.join("libtcir_cpu_v3test.a");
    let cpu_dis = run(Command::new(bin.join("llvm-objdump"))
        .args(["-d"])
        .arg(&cpu_lib));
    assert!(
        cpu_dis.contains("cpuid") && cpu_dis.contains("xgetbv"),
        "cpu check must run cpuid + xgetbv:\n{cpu_dis}"
    );
    for forbidden in [
        "vmov",
        "vxor",
        "vadd",
        "vmul",
        "vzeroupper",
        "tzcnt",
        "lzcnt",
        "popcnt",
        "shrx",
        "andn",
        "movbe",
    ] {
        assert!(
            !cpu_dis.contains(forbidden),
            "cpu check must stay baseline x86-64 (found {forbidden}):\n{cpu_dis}"
        );
    }
    let out2 = d.join("out2");
    fs::create_dir(&out2).unwrap();
    run(Command::new(&script)
        .env("CARGO_MANIFEST_DIR", &d)
        .env("CARGO_PKG_NAME", "v3test2")
        .env("TARGET", target)
        .env("OUT_DIR", &out2)
        .env("TCIR_LLVM_BIN", &bin)
        .env("CARGO_CFG_TARGET_FEATURE", v3_features)
        .env("TCIR_CACHE", "0")
        .env("TCIR_LLC_JOBS", "1")
        .env("TCIR_THINLTO", "0")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("TCIR_EXTRA_LLC"));
    let main_c = d.join("main.c");
    fs::write(&main_c, "int main(void) { return 0; }\n").unwrap();
    if Command::new("cc").arg("--version").output().is_ok() {
        let pass_exe = d.join("cpu_pass");
        run(Command::new("cc")
            .arg(&main_c)
            .arg("-Wl,--whole-archive")
            .arg(&cpu_lib)
            .arg(out2.join("libtcir_cpu_v3test2.a"))
            .arg("-Wl,--no-whole-archive")
            .arg("-o")
            .arg(&pass_exe));
        let host_is_v3 = std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("bmi1")
            && std::arch::is_x86_feature_detected!("bmi2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("f16c")
            && std::arch::is_x86_feature_detected!("lzcnt")
            && std::arch::is_x86_feature_detected!("movbe")
            && std::arch::is_x86_feature_detected!("popcnt");
        let st = Command::new(&pass_exe).output().unwrap();
        if host_is_v3 {
            assert!(
                st.status.success(),
                "v3 cpu check failed on v3 host: {}",
                String::from_utf8_lossy(&st.stderr)
            );
        } else {
            assert_eq!(st.status.code(), Some(1));
        }

        // Negative execution check: an unsupported feature bit (reserved leaf 1 ECX bit 16)
        // must fail cleanly with exit code 1 and a clear stderr message before `main` runs.
        let mut bad_spec = cpu_check_spec(target, v3_features).unwrap();
        bad_spec.leaf1_ecx |= 1 << 16;
        let bad_ll = d.join("bad_cpu.ll");
        let bad_obj = d.join("bad_cpu.o");
        fs::write(&bad_ll, cpu_check_ir(target, &bad_spec)).unwrap();
        run(Command::new(bin.join("llc"))
            .args([
                "-O2",
                "-filetype=obj",
                "-relocation-model=pic",
                "-mcpu=x86-64",
                "-o",
            ])
            .arg(&bad_obj)
            .arg(&bad_ll));
        let fail_exe = d.join("cpu_fail");
        run(Command::new("cc")
            .arg(&main_c)
            .arg(&bad_obj)
            .arg("-o")
            .arg(&fail_exe));
        let out_fail = Command::new(&fail_exe).output().unwrap();
        let err = String::from_utf8_lossy(&out_fail.stderr);
        assert_eq!(
            out_fail.status.code(),
            Some(1),
            "expected clean exit(1), got {:?}, stderr={err}",
            out_fail.status
        );
        assert!(
            err.contains("fatal: this binary requires x86-64 CPU features")
                && err.contains("avx2")
                && !err.contains("-C target-cpu"),
            "unexpected cpu-check stderr: {err}"
        );
        // Verify CpuCheckSpec helper returns None on default Linux/Windows/macOS and non-x86 targets,
        // and only checks features beyond each target's own default.
        assert_eq!(cpu_check_spec(target, "fxsr,sse,sse2"), None);
        assert_eq!(
            cpu_check_spec("x86_64-pc-windows-msvc", "cmpxchg16b,fxsr,sse,sse2,sse3"),
            None
        );
        assert_eq!(
            cpu_check_spec(
                "x86_64-apple-darwin",
                "cmpxchg16b,fxsr,sse,sse2,sse3,ssse3,sse4.1"
            ),
            None
        );
        assert_eq!(
            cpu_check_spec("aarch64-unknown-linux-gnu", v3_features),
            None
        );
        let win_extra = cpu_check_spec(
            "x86_64-pc-windows-msvc",
            "cmpxchg16b,fxsr,sse,sse2,sse3,ssse3,sse4.2",
        )
        .unwrap();
        assert_eq!(win_extra.names, vec!["ssse3", "sse4.2"]);
        let mac_extra = cpu_check_spec(
            "x86_64-apple-darwin",
            "cmpxchg16b,fxsr,sse,sse2,sse3,ssse3,sse4.1,sse4.2,popcnt",
        )
        .unwrap();
        assert_eq!(mac_extra.names, vec!["sse4.2", "popcnt"]);

        // Verify unchecked above-v3 features warning (H459): empty for baseline/v3, lists avx512* for v4.
        assert!(unchecked_x86_64_features(target, "fxsr,sse,sse2").is_empty());
        assert!(unchecked_x86_64_features(target, v3_features).is_empty());
        assert!(
            unchecked_x86_64_features("x86_64-pc-windows-msvc", "cmpxchg16b,fxsr,sse,sse2,sse3")
                .is_empty()
        );
        assert!(
            unchecked_x86_64_features(
                "x86_64-apple-darwin",
                "cmpxchg16b,fxsr,sse,sse2,sse3,ssse3,sse4.1"
            )
            .is_empty()
        );
        let v4_features = format!("{v3_features},avx512bw,avx512cd,avx512dq,avx512f,avx512vl");
        assert_eq!(
            unchecked_x86_64_features(target, &v4_features),
            vec!["avx512bw", "avx512cd", "avx512dq", "avx512f", "avx512vl"]
        );
        let v4_out = run(Command::new(&script)
            .env("CARGO_MANIFEST_DIR", &d)
            .env("CARGO_PKG_NAME", "v4test")
            .env("TARGET", target)
            .env("OUT_DIR", &out2)
            .env("TCIR_LLVM_BIN", &bin)
            .env("CARGO_CFG_TARGET_FEATURE", &v4_features)
            .env("TCIR_CACHE", "0")
            .env("TCIR_LLC_JOBS", "1")
            .env("TCIR_THINLTO", "0")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("TCIR_EXTRA_LLC"));
        assert!(
            v4_out.contains("cargo:warning=tcir: x86-64 startup CPU check covers up to x86-64-v3; unchecked target features: avx512bw, avx512cd, avx512dq, avx512f, avx512vl"),
            "expected build-time warning for unchecked above-v3 features:\n{v4_out}"
        );

        let _ = CpuCheckSpec {
            leaf1_ecx: 0,
            leaf7_ebx: 0,
            ext1_ecx: 0,
            need_ymm: false,
            names: vec![],
        };
    }
    fs::remove_dir_all(&d).unwrap();
}

#[test]
#[should_panic(expected = "frame-pointer")]
fn extra_llc_refuses_frame_pointer_all_on_x86_64() {
    let mut c = cfg();
    c.extra_llc("-frame-pointer=all");
}

#[test]
fn extra_llc_allows_frame_pointer_none_on_x86_64() {
    let mut c = cfg();
    c.extra_llc("-frame-pointer=none");
    assert!(c.llc_args.iter().any(|a| a == "-frame-pointer=none"));
}

#[test]
fn bounded_switch_native_cache_key() {
    let mark = b"], !tc.bounded.switch !{}";
    for mut base in [
        cfg(),
        cfg().native_sse(),
        Config::for_target("aarch64-apple-darwin", "", String::new()),
        Config::for_target("aarch64-unknown-linux-gnu", "", String::new()),
    ] {
        assert!(base.for_module(b"switch i32 %v, label %m []").is_none());
        let tuned = base.for_module(mark).unwrap();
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
        assert!(base.for_module(mark).is_none());
    }
    for target in ["riscv64gc-unknown-linux-gnu", "wasm32-unknown-unknown"] {
        assert!(
            Config::for_target(target, "", String::new())
                .for_module(mark)
                .is_none()
        );
    }
}

#[test]
fn machine_passes_only_change_native_x86_llc() {
    for (mark, flag, arm64_has) in [
        (
            "!tc.load.branch.chain = !{}",
            "-tail-dup-placement-threshold=4",
            true,
        ),
        (
            "br label %b1, !llvm.loop !10, !tc.move.reduction !{}",
            "-x86-cmov-converter=false",
            false,
        ),
    ] {
        let mark = mark.as_bytes();
        for mut base in [cfg(), cfg().native_sse()] {
            assert!(base.for_module(b"br label %next").is_none());
            let tuned = base.for_module(mark).unwrap();
            assert_eq!(tuned.opt_args, base.opt_args);
            assert_eq!(tuned.llc_args.last().unwrap(), flag);
            assert_ne!(
                object_key(&base.key(), mark),
                object_key(&tuned.key(), mark)
            );
            base.enable_thinlto();
            assert!(base.for_module(mark).is_none());
        }
        for target in ["aarch64-unknown-linux-gnu", "aarch64-apple-darwin"] {
            let other = Config::for_target(target, "", String::new());
            assert_eq!(other.for_module(mark).is_some(), arm64_has, "{target}");
            if arm64_has {
                assert_eq!(
                    other.for_module(mark).unwrap().llc_args.last().unwrap(),
                    flag
                );
            }
        }
        for target in ["riscv64gc-unknown-linux-gnu", "wasm32-unknown-unknown"] {
            let other = Config::for_target(target, "", String::new());
            assert!(other.for_module(mark).is_none());
        }
    }
}

#[test]
fn unswitch_conditional_exchanges_and_key_the_pass() {
    let ir = b"select i1 %serial, i32 %carried, i32 %read, !tc.exchange !{}";
    let pass = "-enable-nontrivial-unswitch";
    for mut base in [
        cfg(),
        cfg().native_sse(),
        Config::for_target("aarch64-apple-darwin", "", String::new()),
    ] {
        for thin in [false, true] {
            if thin {
                base.enable_thinlto();
            }
            let ordinary = b"br i1 %guard, label %range7_serial, label %range7_ordinary";
            assert!(base.for_module(ordinary).is_none());
            let tuned = base.for_module(ir).unwrap();
            assert_eq!(tuned.opt_args.last().unwrap(), pass);
            assert_eq!(tuned.llc_args, base.llc_args);
            assert_ne!(object_key(&tuned.key(), ir), object_key(&base.key(), ir));
        }
    }
    for target in ["riscv64gc-unknown-linux-gnu", "wasm32-unknown-unknown"] {
        let other = Config::for_target(target, "", String::new());
        assert!(other.for_module(ir).is_none());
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
  ret ptr @data
}
define i64 @invoke(ptr %st, ptr %mem) {
  %r = call i64 @t_1000(ptr %st, ptr %mem, i32 4096)
  ret i64 %r
}
"#,
    )
    .unwrap();
    fs::write(
        d.join("main.c"),
        r#"
#include <stdint.h>
extern const int *address(void);
extern uint64_t invoke(void *, void *);
int main(void) {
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
    // Default (unset) enables ThinLTO on Linux ELF and wasm32; TCIR_THINLTO=0 opts out.
    // Change only the callee last. Cached caller bitcode must import the new body.
    for (mode, hits, value) in [
        (Some("0"), 0, 1),
        (None, 0, 1),
        (Some("0"), 2, 1),
        (Some("1"), 2, 1),
        (None, 1, 2),
    ] {
        let thin = mode != Some("0");
        let callee = region(0x1000, &[0xb8, value, 0, 0, 0, 0xc3]);
        fs::write(ir.join("t_1000.ll"), &texts(&[callee])["t_1000.ll"]).unwrap();
        cmd.env_remove("TCIR_THINLTO");
        if let Some(m) = mode {
            cmd.env("TCIR_THINLTO", m);
        }
        let output = run(&mut cmd);
        assert!(
            String::from_utf8_lossy(&output).contains("cargo:rerun-if-env-changed=TCIR_THINLTO")
        );
        let report = fs::read_to_string(out.join("tcir-cache.txt")).unwrap();
        assert!(report.contains(&format!("{hits} cache hits")), "{report}");
        assert_eq!(out.join("tcir-thin.o").exists(), thin);
        assert_eq!(out.join("t_1000.bc").exists(), thin);
        assert_eq!(out.join("t_1000.o").exists(), !thin);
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
    // Unsupported targets fall back when unset and reject explicit TCIR_THINLTO=1.
    let bad = cmd
        .env("TCIR_THINLTO", "1")
        .env("TARGET", "aarch64-apple-darwin")
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("TCIR_THINLTO=1 requires"));
    // Linux AArch64 also supports default ThinLTO without x86-only backend flags.
    let valid_ll = fs::read_to_string(ir.join("t_2000.ll-x86_64")).unwrap();
    fs::write(ir.join("t_2000.ll"), valid_ll).unwrap();
    let aarch64 = cmd
        .env_remove("TCIR_THINLTO")
        .env("TARGET", "aarch64-unknown-linux-gnu")
        .output()
        .unwrap();
    assert!(
        aarch64.status.success(),
        "{}",
        String::from_utf8_lossy(&aarch64.stderr)
    );
    assert!(out.join("tcir-thin.o").exists());
    fs::remove_dir_all(&d).unwrap();
}

#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
#[test]
fn darwin_arm64_thinlto_links_and_runs_register_bodies() {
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
    let target = "aarch64-apple-darwin";
    let root = run(Command::new("rustc").args(["--print", "sysroot"]));
    let bin = Path::new(std::str::from_utf8(&root).unwrap().trim())
        .join("lib/rustlib")
        .join(target)
        .join("bin");
    if !bin.join("opt").is_file() || Command::new("cc").arg("--version").output().is_err() {
        eprintln!("macOS ThinLTO link test requires rustup llvm-tools and cc");
        return;
    }
    let has_liblto = Path::new("/opt/homebrew/opt/llvm/lib/libLTO.dylib").is_file()
        || Path::new("/usr/local/opt/llvm/lib/libLTO.dylib").is_file();
    let d = scratch("thin-darwin");
    let out = d.join("out");
    let ir = d.join("ir");
    fs::create_dir(&out).unwrap();
    fs::create_dir(&ir).unwrap();
    fs::write(ir.join("t_1000.ll"), "wrong target").unwrap();
    fs::write(ir.join("t_2000.ll"), "wrong target").unwrap();
    fs::write(
        ir.join("t_1000.ll-aarch64"),
        r#"
define hidden preserve_nonecc { i32, i32, i32, i32, i64, i32, i32, i64, double } @tr_1000(
    ptr %st, ptr %mem, i32 %pc_in,
    i64 %u0, i64 %u1, i64 %u2, i64 %u3, i64 %u4, i64 %u5,
    i32 %eax, i32 %ecx, i32 %edx, i32 %ebx, i32 %esp, i32 %ebp, i32 %esi, i32 %edi) {
  %sum = add i32 %eax, 41
  %esp64 = zext i32 %esp to i64
  %edi64 = zext i32 %edi to i64
  %r0 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } poison, i32 %sum, 0
  %r1 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r0, i32 %ecx, 1
  %r2 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r1, i32 %edx, 2
  %r3 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r2, i32 %ebx, 3
  %r4 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r3, i64 %esp64, 4
  %r5 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r4, i32 %ebp, 5
  %r6 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r5, i32 %esi, 6
  %r7 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r6, i64 %edi64, 7
  %r8 = insertvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r7, double 0.0, 8
  ret { i32, i32, i32, i32, i64, i32, i32, i64, double } %r8
}
"#,
    )
    .unwrap();
    fs::write(
        ir.join("t_2000.ll-aarch64"),
        r#"
declare hidden preserve_nonecc { i32, i32, i32, i32, i64, i32, i32, i64, double } @tr_1000(
    ptr, ptr, i32, i64, i64, i64, i64, i64, i64,
    i32, i32, i32, i32, i32, i32, i32, i32)
@tcir_bodies_1000 = dso_local constant [1 x i32] [
  i32 trunc (i64 sub (i64 ptrtoint (ptr @tr_1000 to i64), i64 ptrtoint (ptr @tcir_bodies_1000 to i64)) to i32)
], align 4
define weak_odr i32 @invoke(i32 %x) {
  %r = notail call preserve_nonecc { i32, i32, i32, i32, i64, i32, i32, i64, double } @tr_1000(
      ptr null, ptr null, i32 4096,
      i64 poison, i64 poison, i64 poison, i64 poison, i64 poison, i64 poison,
      i32 %x, i32 0, i32 0, i32 0, i32 0, i32 0, i32 0, i32 0)
  %eax = extractvalue { i32, i32, i32, i32, i64, i32, i32, i64, double } %r, 0
  ret i32 %eax
}
"#,
    )
    .unwrap();
    fs::write(
        d.join("main.c"),
        r#"
#include <stdint.h>
extern const int32_t tcir_bodies_1000[1];
extern int32_t invoke(int32_t);
int main(void) {
    return invoke(1) != 42 || tcir_bodies_1000[0] == 0;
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
        .env("TCIR_CACHE", "0")
        .env("TCIR_LLC_JOBS", "2");
    let modes: &[Option<&str>] = if has_liblto {
        &[Some("0"), Some("1")]
    } else {
        &[Some("0")]
    };
    for &mode in modes {
        cmd.env_remove("TCIR_THINLTO");
        if let Some(m) = mode {
            cmd.env("TCIR_THINLTO", m);
        }
        run(&mut cmd);
        let thin = mode == Some("1");
        assert_eq!(out.join("tcir-thin.o").exists(), thin);
        run(Command::new("cc").current_dir(&d).args([
            "main.c",
            "out/libtcir_cache.a",
            "-o",
            "run",
        ]));
        run(&mut Command::new(d.join("run")));
    }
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
    // When an `.ll-aarch64` register-form variant exists, ARM64 targets pick it over `.ll`.
    std::fs::write(d.join("t_1000.ll-aarch64"), "; arm64 body\n").unwrap();
    for target in ["aarch64-apple-darwin", "aarch64-unknown-linux-gnu"] {
        assert_eq!(
            module_sources(&d, target),
            [d.join("t_1000.ll-aarch64"), d.join("t_4000.ll")]
        );
    }
    // H3: TCIR_CHECKED_DEPTH=1 (`checked = true`) selects portable `.ll` on both x86-64 and ARM64.
    for target in [
        "x86_64-unknown-linux-gnu",
        "aarch64-apple-darwin",
        "aarch64-unknown-linux-gnu",
    ] {
        assert_eq!(
            super::tcir_build::module_sources_with(&d, target, true),
            [d.join("t_1000.ll"), d.join("t_4000.ll")],
            "TCIR_CHECKED_DEPTH=1 must select portable .ll for {target}"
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
    assert!(rendered["t_1000.ll"].contains("define dso_local i64 @t_1000("));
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
            assert!(caller.contains("declare dso_local i64 @t_1000("));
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
    assert!(mixed.contains("declare dso_local i64 @t_3000("));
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
fn static_callback_table_from_factory() {
    // The factory publishes one method itself and forwards another slot
    // to a helper taking the table base in EAX. No profile or image data.
    let installer = region(0x2000, &[0xc7, 0x40, 8, 0, 0x30, 0, 0, 0xc3]);
    let factory = region(
        0x4000,
        &[
            0xb8, 0, 0x80, 0, 0, // mov eax,8000
            0xe8, 0xf6, 0xdf, 0xff, 0xff, // call 2000
            0xc7, 0x05, 4, 0x80, 0, 0, 0, 0x10, 0, 0, // mov [8004],1000
            0xb8, 0, 0x80, 0, 0, 0xc3, // return 8000
        ],
    );
    let init = region(
        0x5000,
        &[
            0xe8, 0xfb, 0xef, 0xff, 0xff, // call 4000
            0xa3, 0, 0x90, 0, 0, 0xc3, // mov [9000],eax
        ],
    );
    let user = |pc, slot| {
        region(
            pc,
            &[
                0x8b, 0x3d, 0, 0x90, 0, 0, // mov edi,[9000]
                0x83, 0xc7, slot, // add edi,slot
                0xff, 0x17, 0xc3, // call [edi] / ret
            ],
        )
    };
    let mut entries = [
        a(),
        c(),
        installer,
        factory,
        init,
        user(0x6000, 4),
        user(0x7000, 8),
        user(0xa000, 12),
    ];
    let expected = [(0x6009, vec![0x1000]), (0x7009, vec![0x3000])].into();
    assert_eq!(crate::llvm::Callbacks::new(&entries).sites(), expected);
    entries.reverse();
    assert_eq!(crate::llvm::Callbacks::new(&entries).sites(), expected);
    let mut plan = crate::llvm::Indirect::new(&entries, &[], |_| true);
    plan.bind_profile(&entries, &expected, |_| true);
    let ll = modules(&entries, &resolve, plan)
        .find(|(name, _)| name == "t_7000.ll")
        .unwrap()
        .1;
    assert!(ll.contains("load i32, ptr"));
    assert!(ll.contains("call i32 @tcig_3000(ptr %st, i32 %"));
}

#[test]
fn static_callback_supplied_on_stack() {
    let init = region(
        0x2000,
        &[
            0x68, 0, 0x10, 0, 0, // push 1000
            0x6a, 0, // push 0
            0xe8, 0xf4, 0x1f, 0, 0, 0xc3, // call 4000 / ret
        ],
    );
    let setter = region(
        0x4000,
        &[
            0x8b, 0x4c, 0x24, 8, // mov ecx,[esp+8]
            0x89, 0x48, 4, 0xc3, // mov [eax+4],ecx / ret
        ],
    );
    let caller = region(
        0x5000,
        &[
            0xa1, 0, 0x90, 0, 0, // mov eax,[9000]
            0xff, 0x50, 4, 0xc3, // call [eax+4] / ret
        ],
    );
    let mut entries = vec![a(), c(), init, setter, caller];
    assert_eq!(
        crate::llvm::Callbacks::new(&entries).sites(),
        [(0x5005, vec![0x1000])].into()
    );
    // An unrelated receiver can use the same field for another callback.
    entries.push(region(
        0x6000,
        &[
            0x68, 0, 0x30, 0, 0, 0x6a, 0, 0xe8, 0xf4, 0xdf, 0xff, 0xff, 0xc3,
        ],
    ));
    assert!(crate::llvm::Callbacks::new(&entries).sites().is_empty());
}

/// A prediction from the code alone gets a shim that compares the actual
/// target and otherwise dispatches, and none for a function left out as cold.
#[test]
fn static_callback_shim_compares_the_target() {
    let init = [0x68, 0, 0x10, 0, 0, 0x6a, 0, 0xe8, 0xf4, 0x1f, 0, 0, 0xc3];
    let setter = [0x8b, 0x4c, 0x24, 8, 0x89, 0x48, 4, 0xc3];
    let caller = [0xa1, 0, 0x90, 0, 0, 0xff, 0x50, 4, 0xc3];
    let d = std::env::temp_dir().join(format!("tc-ir-static-callback-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (state, _) = super::tests_tcdos::instrs32(&[]);
    for missing in [false, true] {
        let mut owner: std::collections::BTreeMap<u32, u32> = [0x1000, 0x2000, 0x4000, 0x5000]
            .into_iter()
            .map(|pc| (pc, pc))
            .collect();
        if missing {
            owner.remove(&0x1000);
        }
        let part = super::func::Partition {
            jump_targets: Default::default(),
            incomplete_jumps: Default::default(),
            trimmed_jump_targets: Default::default(),
            funcs: Vec::new(),
            owner,
            emitted_blocks: 0,
            split: Default::default(),
        };
        let mut cg = super::CodeGen::new(&state, false, false, false);
        cg.call_guards.clear();
        let mut ir = super::tcir::Ir::default();
        ir.regions = vec![
            a(),
            region(0x2000, &init),
            region(0x4000, &setter),
            region(0x5000, &caller),
        ];
        cg.finish_ir(d.to_str().unwrap(), &ir, &part, None).unwrap();
        let text = std::fs::read_to_string(d.join("ir/t_5000.ll")).unwrap();
        assert_eq!(
            text.contains("call i32 @tcig_1000(ptr %st, i32 %"),
            !missing
        );
        assert_eq!(text.contains("call i32 @tcir_dispatch("), missing);
        let shim = cg.buf.lines().find(|l| l.contains("fn tcig_1000("));
        assert_eq!(shim.is_some(), !missing);
        if !missing {
            let at = cg.buf.find("fn tcig_1000(").unwrap();
            let body = &cg.buf[at..];
            let compare =
                "if target == 0x1000 && runtime::tcir::cached_leaf(st, 0x1000, f_1000) != 0";
            assert!(body.find(compare) < body.find("runtime::tcir::tcir_dispatch(st, target)"));
            assert!(body.contains(compare));
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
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
fn late_strength_reduction_is_scoped_and_keyed() {
    let product = "  %z = mul i32 %x, %y\n";
    let sparse = product.repeat(15);
    let split = format!("{sparse}b2:\n{product}");
    let constant = format!("{sparse}  %z = mul i32 %x, 7\n");
    let dense = product.repeat(16);
    for mut base in [
        cfg(),
        cfg().native_sse(),
        Config::for_target("aarch64-apple-darwin", "", String::new()),
    ] {
        for thin in [false, true] {
            if thin {
                base.enable_thinlto();
            }
            for text in [&sparse, &split, &constant] {
                assert!(base.for_module(text.as_bytes()).is_none());
            }
            let tuned = base.for_module(dense.as_bytes()).unwrap();
            assert!(tuned.opt_args[0].ends_with(",slsr)"));
            assert_eq!(tuned.opt_args[1..], base.opt_args[1..]);
            assert_eq!(tuned.llc_args, base.llc_args);
            assert_ne!(
                object_key(&base.key(), dense.as_bytes()),
                object_key(&tuned.key(), dense.as_bytes())
            );
            let scoped = format!("{dense}select i1 %serial, i32 %a, i32 %b, !tc.exchange !{{}}");
            let both = base.for_module(scoped.as_bytes()).unwrap();
            assert_eq!(both.opt_args[0], tuned.opt_args[0]);
            assert!(
                both.opt_args
                    .iter()
                    .any(|a| a == "-enable-nontrivial-unswitch")
            );
        }
    }
    for target in ["riscv64gc-unknown-linux-gnu", "wasm32-unknown-unknown"] {
        let other = Config::for_target(target, "", String::new());
        assert!(other.for_module(dense.as_bytes()).is_none());
    }
}

#[test]
fn modules_for_target_emits_only_needed_variants() {
    use super::Target;
    use super::tcir::modules_for;
    let rs = [region(0x1000, &[0x31, 0xc0, 0xc3])];
    let resolve = |_: u32| None;
    let make_plan = || {
        let mut p = crate::llvm::Indirect::default();
        p.registers = Some(&crate::calls::X86_64);
        p
    };
    let names = |t: Option<Target>| -> Vec<String> {
        let mut v: Vec<String> = modules_for(&rs, &resolve, make_plan(), t)
            .map(|(n, _)| n)
            .collect();
        v.sort();
        v
    };
    assert_eq!(
        names(Some(Target::Wasm)),
        vec!["t_1000.ll", "t_1000.ll-wasm32"]
    );
    assert_eq!(
        names(Some(Target::Native)),
        vec!["t_1000.ll", "t_1000.ll-aarch64", "t_1000.ll-x86_64"]
    );
    assert_eq!(
        names(None),
        vec![
            "t_1000.ll",
            "t_1000.ll-aarch64",
            "t_1000.ll-wasm32",
            "t_1000.ll-x86_64"
        ]
    );
}

#[test]
#[should_panic(expected = "iOS targets are not supported")]
fn for_target_refuses_ios() {
    let _ = Config::for_target("aarch64-apple-ios", "", String::new());
}
