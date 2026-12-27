//! Issue 3001: on the web a translated function's frame is its parameters plus every local it
//! declares, and the bound on nested calls has to come from the largest one (p2c in IR mode: 441
//! locals, a Safari worker's stack gone 50 calls deep under a fixed bound of 200). The generated
//! crate's build.rs measures the objects it links (tcir_build.rs wasm_frame) and hands the
//! largest to the crate as TCIR_FRAME, which the generated init notes.
use super::tcir_build::{Config, wasm_frame};

fn leb(mut n: u32) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        out.push(if n != 0 { b | 0x80 } else { b });
        if n == 0 {
            return out;
        }
    }
}

fn section(id: u8, body: &[u8]) -> Vec<u8> {
    cat(&[&[id], &leb(body.len() as u32), body])
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn vec(items: &[Vec<u8>]) -> Vec<u8> {
    cat(&[&leb(items.len() as u32), &items.concat()])
}

const I32: u8 = 0x7f;
const I64: u8 = 0x7e;
const F64: u8 = 0x7c;
const V128: u8 = 0x7b;

/// An object as llc writes one, assembled from the WebAssembly binary format by hand: `funcs`
/// are (parameter types, groups of (count, type) locals), each with a type of its own after
/// the type of the one imported function; "linking" stands for the custom sections llc adds.
fn object(funcs: &[(&[u8], &[(u32, u8)])]) -> Vec<u8> {
    let mut types = vec![cat(&[&[0x60], &vec(&vec![vec![I32]; 5]), &vec(&[])])];
    let mut bodies = Vec::new();
    for (params, locals) in funcs {
        let params: Vec<Vec<u8>> = params.iter().map(|&t| vec![t]).collect();
        types.push(cat(&[&[0x60], &vec(&params), &vec(&[vec![I64]])]));
        let groups: Vec<Vec<u8>> = locals.iter().map(|&(n, t)| cat(&[&leb(n), &[t]])).collect();
        // i64.const 0, end
        let body = cat(&[&vec(&groups), &[0x42, 0, 0x0b]]);
        bodies.push(cat(&[&leb(body.len() as u32), &body]));
    }
    let import = cat(&[&[3], b"env", &[6], b"callee", &[0, 0]]);
    let indices: Vec<Vec<u8>> = (1..=funcs.len() as u32).map(leb).collect();
    [
        b"\0asm\x01\0\0\0".to_vec(),
        section(1, &vec(&types)),
        section(2, &vec(&[import])),
        section(3, &vec(&indices)),
        section(10, &vec(&bodies)),
        section(0, &cat(&[&[7], b"linking", &[2]])),
    ]
    .concat()
}

/// A function's frame is its parameters plus the locals of every group; an object's is its
/// largest function's. The imported function's five parameters aren't anyone's frame.
#[test]
fn frame_is_parameters_plus_declared_locals() {
    // p2c's t_437c00_ret: three parameters and 438 locals of four types.
    let big: &[(u32, u8)] = &[(300, I32), (100, I64), (37, F64), (1, V128)];
    let obj = object(&[
        (&[I32, I32, I32], &[(3, I32), (2, I64)]),
        (&[I32, I32, I32], big),
        (&[], &[]),
    ]);
    assert_eq!(wasm_frame(&obj), Some(441));
    assert_eq!(wasm_frame(&object(&[(&[I32, I32], &[])])), Some(2));
    assert_eq!(wasm_frame(&object(&[(&[], &[(7, F64)])])), Some(7));
    // A count of more than one byte, and one past 32 bits' worth of locals.
    assert_eq!(
        wasm_frame(&object(&[(&[I32], &[(70_000, I32)])])),
        Some(70_001)
    );
    let huge = object(&[(&[I32], &[(u32::MAX, I32), (5, I64)])]);
    assert_eq!(wasm_frame(&huge), Some(u32::MAX));
}

/// An object without code (data only) has no frame; that is measured, not unknown.
#[test]
fn an_object_without_functions_measures_zero() {
    assert_eq!(wasm_frame(&object(&[])), Some(0));
    assert_eq!(wasm_frame(b"\0asm\x01\0\0\0"), Some(0));
}

/// What isn't a wasm object whose frames can be read is refused (the build then fails), never
/// taken for an object without frames: another format, a cut-off file, a body that runs past
/// its section, code without its function section, a type the measurement doesn't know.
#[test]
fn what_cant_be_measured_is_refused() {
    let obj = object(&[(&[I32, I32, I32], &[(3, I32), (2, I64)])]);
    assert_eq!(wasm_frame(&obj), Some(8));
    assert_eq!(wasm_frame(b""), None);
    assert_eq!(wasm_frame(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0"), None);
    assert_eq!(wasm_frame(b"BC\xc0\xde\x35\x14\0\0\x05\0\0\0"), None);
    for cut in [5, 9, 12, 20, obj.len() - 12, obj.len() - 1] {
        assert_eq!(wasm_frame(&obj[..cut]), None, "cut at {cut}");
    }
    // The code section alone: bodies whose types nothing declares.
    let body = vec![1, 3, I32, 0x42, 0, 0x0b];
    let code = section(10, &vec(&[cat(&[&leb(body.len() as u32), &body])]));
    assert_eq!(wasm_frame(&cat(&[b"\0asm\x01\0\0\0", &code])), None);
    // A body that claims more bytes than its section has.
    let mut long = obj.clone();
    let at = long.windows(3).position(|w| w == [0x42, 0, 0x0b]).unwrap();
    // (Its size byte comes before its two local groups: count, then (3, i32), (2, i64).)
    long[at - 6] = 0x7f;
    assert_eq!(wasm_frame(&long), None);
    // A local of a typed reference (ref null <type>: two bytes), which llc doesn't write for us.
    let mut typed = obj.clone();
    typed[at - 1] = 0x63;
    assert_eq!(wasm_frame(&typed), None);
}

/// The generated init notes the frame its build measured, once, and the wasm module carries
/// it in the "tcir.frame" section for build-wasm.sh's check; a module whose build measured
/// none (Rust mode, native) has no TCIR_FRAME and notes 0.
#[test]
fn init_notes_the_measured_frame() {
    let (text, _) = super::tests::gen_init_dll(false);
    let konst =
        "const TCIR_FRAME: u32 = runtime::interrupt::frame_of(option_env!(\"TCIR_FRAME\"));";
    assert_eq!(text.matches(konst).count(), 1, "{text}");
    assert_eq!(
        text.matches("runtime::interrupt::note_frame(TCIR_FRAME);")
            .count(),
        1,
        "{text}"
    );
    let init = text.find("fn init(").unwrap();
    assert!(text.find("note_frame").unwrap() > init, "{text}");
    let section = "#[cfg(target_family = \"wasm\")]\n#[used]\n#[unsafe(link_section = \"tcir.frame\")]\nstatic TCIR_FRAME_NOTE: [u8; 4] = TCIR_FRAME.to_le_bytes();";
    assert!(text.contains(section), "{text}");
}

/// The build script itself, with the real opt and llc: for a wasm target it prints the largest
/// frame of the objects it linked as TCIR_FRAME, the same from the object cache as from a
/// compile, and fails on an object it can't measure; for a native target it prints none. The
/// expected frame is counted from llc's own assembly listing (`.functype`, `.local`) of the
/// same functions, not from the measurement.
#[test]
fn build_script_hands_the_largest_frame_to_the_crate() {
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
    let verbose = run(Command::new("rustc").arg("-vV"));
    let host = verbose
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .unwrap();
    let root = run(Command::new("rustc").args(["--print", "sysroot"]));
    let bin = Path::new(root.trim())
        .join("lib/rustlib")
        .join(host)
        .join("bin");
    if !bin.join("opt").is_file() || !bin.join("llc").is_file() {
        eprintln!("the frame test of the build script requires rustup's llvm-tools");
        return;
    }
    let d = std::env::temp_dir().join(format!("tc-tcir-frame-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let (out, ir) = (d.join("out"), d.join("ir"));
    fs::create_dir_all(&out).unwrap();
    fs::create_dir_all(&ir).unwrap();
    // Two modules: a loop over six values that all live across a call (locals), and a leaf.
    let wide = r#"
declare i32 @callee(i32)
define i32 @t_1000(ptr %p, i32 %n, i32 %pc) {
entry:
  br label %loop
loop:
  %i = phi i32 [ 0, %entry ], [ %i2, %loop ]
  %a = phi i32 [ 1, %entry ], [ %a2, %loop ]
  %b = phi i32 [ 2, %entry ], [ %b2, %loop ]
  %c = phi i64 [ 3, %entry ], [ %c2, %loop ]
  %d = phi double [ 4.0, %entry ], [ %d2, %loop ]
  %q = getelementptr i32, ptr %p, i32 %i
  %v = load volatile i32, ptr %q
  %r = call i32 @callee(i32 %v)
  %a2 = add i32 %a, %r
  %b2 = xor i32 %b, %a
  %w = zext i32 %r to i64
  %c2 = mul i64 %c, %w
  %f = sitofp i32 %r to double
  %d2 = fadd double %d, %f
  %i2 = add i32 %i, 1
  %more = icmp slt i32 %i2, %n
  br i1 %more, label %loop, label %done
done:
  %x = trunc i64 %c2 to i32
  %y = fptosi double %d2 to i32
  %s1 = add i32 %a2, %b2
  %s2 = add i32 %x, %y
  %s = add i32 %s1, %s2
  ret i32 %s
}
"#;
    let leaf = "define i32 @t_2000(i32 %x) {\n  %y = add i32 %x, 1\n  ret i32 %y\n}\n";
    fs::write(ir.join("t_1000.ll"), wide).unwrap();
    fs::write(ir.join("t_2000.ll"), leaf).unwrap();
    // The build's own opt and llc arguments, with llc writing its listing instead of an
    // object: `.functype name (params) -> (results)`, then `.local type, type...`.
    let features = "atomics,bulk-memory,simd128";
    let cfg = Config::for_target("wasm32-unknown-unknown", features, String::new());
    let listed = |ll: &str| {
        let opt = Command::new(bin.join("opt"))
            .args(&cfg.opt_args)
            .args(["-o", "-"])
            .arg(ir.join(ll))
            .output()
            .unwrap();
        assert!(opt.status.success(), "opt {ll}");
        let bc = d.join(format!("{ll}.bc"));
        fs::write(&bc, opt.stdout).unwrap();
        let args = cfg.llc_args.iter().map(|a| match a.as_str() {
            "-filetype=obj" => "-filetype=asm",
            a => a,
        });
        let asm = run(Command::new(bin.join("llc"))
            .args(args)
            .args(["-o", "-"])
            .arg(&bc));
        assert!(asm.contains(".functype"), "{asm}");
        let count = |list: &str| list.split(',').filter(|t| !t.trim().is_empty()).count();
        // llc lists a function's type twice: with the file's symbols, and under its label,
        // where the function begins (the one counted).
        let (mut frame, mut begun) = (0, false);
        for line in asm.lines().map(str::trim) {
            if let Some(ty) = line.strip_prefix(".functype") {
                if begun {
                    let params = ty.split_once('(').unwrap().1.split_once(')').unwrap().0;
                    frame += count(params);
                }
            } else if let Some(locals) = line.strip_prefix(".local") {
                frame += count(locals);
            }
            begun = line.starts_with("t_") && line.split('#').next().unwrap().trim().ends_with(':');
        }
        frame as u32
    };
    let (wide_frame, leaf_frame) = (listed("t_1000.ll"), listed("t_2000.ll"));
    assert!(
        wide_frame >= 7 && leaf_frame == 1,
        "{wide_frame} {leaf_frame}"
    );

    let script = d.join("build");
    run(Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--edition=2024", "src/codegen/tcir_build.rs", "-o"])
        .arg(&script));
    let mut cmd = Command::new(&script);
    cmd.env("CARGO_MANIFEST_DIR", &d)
        .env("CARGO_PKG_NAME", "frame")
        .env("TARGET", "wasm32-unknown-unknown")
        .env("HOST", host)
        .env("OUT_DIR", &out)
        .env("TCIR_LLVM_BIN", &bin)
        .env("CARGO_CFG_TARGET_FEATURE", features)
        .env_remove("TCIR_THINLTO")
        .env("TCIR_CACHE", "1")
        .env("TCIR_CACHE_DIR", d.join("cache"))
        .env("TCIR_LLC_JOBS", "2");
    let note = |frame: u32| format!("cargo:rustc-env=TCIR_FRAME={frame}\n");
    // Default ThinLTO on wasm32: compiles and caches bitcode, partial-links tcir-thin.o,
    // and measures the linked wasm object's frames.
    for hits in [0, 2] {
        let printed = run(&mut cmd);
        assert!(printed.contains(&note(wide_frame)), "{printed}");
        assert_eq!(printed.matches("TCIR_FRAME").count(), 1, "{printed}");
        assert!(out.join("tcir-thin.o").exists());
        let report = fs::read_to_string(out.join("tcir-cache.txt")).unwrap();
        assert!(report.contains(&format!("{hits} cache hits")), "{report}");
        for f in ["t_1000.bc", "t_2000.bc", "tcir-thin.o"] {
            fs::remove_file(out.join(f)).unwrap();
        }
    }
    // Non-ThinLTO (TCIR_THINLTO=0): compiled per-module objects, then both from the cache.
    cmd.env("TCIR_THINLTO", "0");
    for hits in [0, 2] {
        let printed = run(&mut cmd);
        assert!(printed.contains(&note(wide_frame)), "{printed}");
        assert_eq!(printed.matches("TCIR_FRAME").count(), 1, "{printed}");
        let report = fs::read_to_string(out.join("tcir-cache.txt")).unwrap();
        assert!(report.contains(&format!("{hits} cache hits")), "{report}");
        for o in ["t_1000.o", "t_2000.o"] {
            fs::remove_file(out.join(o)).unwrap();
        }
    }
    // Without the wide module the largest is the leaf's (both modes).
    fs::remove_file(ir.join("t_1000.ll")).unwrap();
    let printed = run(&mut cmd);
    assert!(printed.contains(&note(leaf_frame)), "{printed}");
    let printed = run(cmd.env_remove("TCIR_THINLTO"));
    assert!(printed.contains(&note(leaf_frame)), "{printed}");
    // A cached object that isn't one (here: cut off) fails the build, naming the object.
    cmd.env("TCIR_THINLTO", "0");
    fs::write(ir.join("t_2000.ll"), leaf).unwrap();
    let mut cut = 0;
    let mut pending = vec![d.join("cache")];
    while let Some(dir) = pending.pop() {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                pending.push(p);
            } else if fs::read(&p).is_ok_and(|o| o.starts_with(b"\0asm")) {
                // (A new file: a cached object may be a hard link of one in `out`.)
                fs::remove_file(&p).unwrap();
                fs::write(&p, b"\0asm\x01\0\0\0\x0a").unwrap();
                cut += 1;
            }
        }
    }
    assert_eq!(cut, 2, "the cache's two objects");
    let _ = fs::remove_file(out.join("t_2000.o"));
    let bad = cmd.output().unwrap();
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(
        err.contains("t_2000.o: its frames can't be measured"),
        "{err}"
    );
    assert!(!String::from_utf8_lossy(&bad.stdout).contains("TCIR_FRAME"));

    // A native target measures none (its limit is the native stack's, as before): no number.
    if host.starts_with("x86_64-") {
        fs::write(ir.join("t_1000.ll"), wide).unwrap();
        let printed = run(cmd
            .env("TARGET", host)
            .env("CARGO_CFG_TARGET_FEATURE", "sse2")
            .env("TCIR_CACHE", "0"));
        assert!(!printed.contains("TCIR_FRAME"), "{printed}");
        assert!(printed.contains("cargo:rustc-link-lib=static=tcir_frame"));
    }
    fs::remove_dir_all(&d).unwrap();
}
