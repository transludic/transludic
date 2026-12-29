//! The Vulkan test programs (win32/vk_host/so/tests/programs, ticket 3490) as 64-bit Windows
//! programs on the direct run, on Mesa's software driver. Expected: what the same source prints as
//! a Linux program on the system's Vulkan loader.
//! Needs cc, clang, lld-link, libvulkan-dev, mesa-vulkan-drivers. No window is opened.
#![cfg(all(target_os = "linux", target_arch = "x86_64", feature = "x64"))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const DRIVER: &str = "/usr/share/vulkan/icd.d/lvp_icd.json";

fn succeeds(c: &mut Command) -> String {
    let o = c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{c:?}: {err}");
    String::from_utf8(o.stdout).unwrap()
}

fn source(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vk_host/so/tests/programs");
    dir.join(format!("{name}.c"))
}

fn linux(name: &str, dir: &Path) -> PathBuf {
    let exe = dir.join(name);
    let mut cc = Command::new("cc");
    cc.args(["-std=gnu11", "-O1", "-w", "-o"]).arg(&exe);
    succeeds(cc.arg(source(name)).args(["-lvulkan", "-lpthread"]));
    exe
}

/// Without a C runtime. The import libraries have the names the object file asks for.
fn windows(name: &str, dir: &Path) -> PathBuf {
    // The system's header directory has C headers too, which aren't for this target.
    let include = dir.join("include");
    std::fs::create_dir_all(&include).unwrap();
    for d in ["vulkan", "vk_video"] {
        std::os::unix::fs::symlink(format!("/usr/include/{d}"), include.join(d)).unwrap();
    }
    let object = dir.join(format!("{name}.obj"));
    let mut cc = Command::new("clang");
    cc.args(["--target=x86_64-pc-windows-msvc", "-std=gnu11", "-O2", "-w"]);
    cc.args(["-ffreestanding", "-fno-builtin", "-fno-stack-protector"]);
    cc.args([
        "-mno-stack-arg-probe",
        "-fno-vectorize",
        "-fno-slp-vectorize",
    ]);
    cc.arg("-isystem").arg(&include).arg("-c").arg(source(name));
    succeeds(cc.arg("-o").arg(&object));

    // An import is a pointer with this prefix; the names lie in the object file's string table.
    let bytes = std::fs::read(&object).unwrap();
    let words = bytes.split(|b| !b.is_ascii_alphanumeric() && *b != b'_');
    let words = words.filter_map(|w| w.strip_prefix(b"__imp_"));
    let names = words.map(|w| String::from_utf8(w.to_vec()).unwrap());
    let (vulkan, kernel): (Vec<_>, Vec<_>) = names.partition(|n| n.starts_with("vk"));
    // The functions of vulkan-1.dll are declared without dllimport: all of vk.xml's core has.
    let core = core_functions(&bytes);
    let exe = dir.join(format!("{name}.exe"));
    let mut link = Command::new("lld-link");
    link.args(["/nologo", "/entry:start", "/subsystem:console"]);
    link.args(["/nodefaultlib", "/machine:x64"]);
    link.arg(format!("/out:{}", exe.display())).arg(&object);
    for (dll, names) in [("vulkan-1", [vulkan, core].concat()), ("kernel32", kernel)] {
        let def = dir.join(format!("{dll}.def"));
        let lib = dir.join(format!("{dll}.lib"));
        let text = format!("LIBRARY {dll}.dll\nEXPORTS\n{}\n", names.join("\n"));
        std::fs::write(&def, text).unwrap();
        let mut c = Command::new("lld-link");
        c.args(["/lib", "/nologo", "/machine:x64"]);
        c.arg(format!("/def:{}", def.display()));
        succeeds(c.arg(format!("/out:{}", lib.display())));
        link.arg(lib);
    }
    succeeds(&mut link);
    exe
}

/// The words of a file that start as Vulkan's functions do. Names a program only prints are among
/// them: harmless in an import library.
fn core_functions(bytes: &[u8]) -> Vec<String> {
    let words = bytes.split(|b| !b.is_ascii_alphanumeric());
    let words = words.filter(|w| w.starts_with(b"vk") && w.len() > 4);
    let mut names: Vec<_> = words
        .map(|w| String::from_utf8(w.to_vec()).unwrap())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// SDL3's library as cargo built it for pe-interp, which links it (as msvcrt_probes.rs).
fn sdl_dir() -> Option<PathBuf> {
    let build = Path::new(env!("CARGO_BIN_EXE_pe-interp"))
        .parent()?
        .join("build");
    std::fs::read_dir(build).ok()?.flatten().find_map(|e| {
        let d = e.path().join("out/build");
        let sdl = e.file_name().to_string_lossy().starts_with("sdl3-sys-");
        (sdl && d.join("libSDL3.so.0").exists()).then_some(d)
    })
}

/// The programs wait for the device without a limit of their own.
fn run(program: &[&Path], dir: &Path) -> Output {
    assert!(Path::new(DRIVER).exists(), "no software driver: {DRIVER}");
    let mut c = Command::new("timeout");
    c.args(["--kill-after=5", "240"]).args(program);
    c.current_dir(dir).env("VK_DRIVER_FILES", DRIVER);
    c.env("THESEUS_HEADLESS", "1")
        .env("SDL_VIDEODRIVER", "dummy");
    c.env("SDL_AUDIODRIVER", "dummy");
    for v in ["DISPLAY", "WAYLAND_DISPLAY", "VK_INSTANCE_LAYERS"] {
        c.env_remove(v);
    }
    if let Some(d) = sdl_dir() {
        c.env("LD_LIBRARY_PATH", d);
    }
    c.output().unwrap()
}

/// What the program prints on the direct run, the log, and its exit code.
fn direct(name: &str) -> (String, String, Option<i32>) {
    let dir = empty_dir(&format!("{name}-direct"));
    let exe = windows(name, &dir);
    let pe = Path::new(env!("CARGO_BIN_EXE_pe-interp"));
    let o = run(&[pe, &exe], &dir);
    std::fs::remove_dir_all(&dir).unwrap();
    let (out, log) = split(&String::from_utf8_lossy(&o.stdout));
    let log = log + &String::from_utf8_lossy(&o.stderr);
    (out, log, o.status.code())
}

fn empty_dir(name: &str) -> PathBuf {
    let id = std::process::id();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("vulkan-{name}-{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What both print, the direct run's log, and its exit code.
fn both(name: &str) -> (String, String, String, Option<i32>) {
    let dir = empty_dir(name);
    let native = run(&[&linux(name, &dir)], &dir);
    let native_out = String::from_utf8(native.stdout).unwrap();
    assert!(
        native.status.success(),
        "{name} as a Linux program: {native_out}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
    let (out, log, code) = direct(name);
    // (ExitProcess has a THESEUS_FAIL line too.)
    let bad = |l: &str| {
        l.contains("THESEUS_WIDE_ARG")
            || l.contains("THESEUS_FAIL") && !l.contains("\"kind\":\"exit\"")
    };
    assert!(!log.lines().any(bad), "{name}: {log}");
    (native_out, out, log, code)
}

/// The program's output without our log's lines, which go to the same place, now and then into
/// the middle of one of the program's.
fn split(text: &str) -> (String, String) {
    let (mut out, mut log) = (String::new(), String::new());
    for line in text.split_inclusive('\n') {
        let levels = ["ERROR /", "WARN  /", "INFO  /", "DEBUG /", "TRACE /"];
        let at = levels.iter().filter_map(|l| line.find(l)).min();
        let (program, ours) = line.split_at(at.unwrap_or(line.len()));
        out.push_str(program);
        log.push_str(ours);
    }
    (out, log)
}

fn same(name: &str) {
    let (native, ours, log, code) = both(name);
    assert_eq!(ours, native, "{log}");
    assert_eq!(code, Some(0), "{log}");
}

#[test]
fn info() {
    same("info");
}

#[test]
fn compute() {
    same("compute");
}

#[test]
fn mapped() {
    same("mapped");
}

#[test]
fn triangle() {
    same("triangle");
}

#[test]
fn threads() {
    same("threads");
}

/// VK_EXT_external_memory_host: a driver's memory made of the program's own.
#[test]
fn hostmem() {
    same("hostmem");
}

/// An allocator of the program's, on four threads at once, and in commands without one.
#[test]
fn callbacks() {
    same("callbacks");
}

/// "VkDebugUtilsMessengerCallbackDataEXT": pMessage is a null-terminated string, whoever sent the
/// message. The loader's own come during vkCreateInstance; the program gives them to strlen,
/// lstrlenA and sprintf, as a debug callback does.
#[test]
fn messages() {
    same("messages");
}

/// All that such a message has, and VK_EXT_debug_report's strings, on several threads. A message
/// that the program sends itself comes back as the structure that it sent.
#[test]
fn names() {
    same("names");
}

/// The one difference is vk_host's, on purpose: the software driver has no depthBounds (feature
/// 14), and creates the device without it (vk_host/so/tests/programs.rs, `refuse`).
#[test]
fn refuse() {
    let (native, ours, log, code) = both("refuse");
    let refused = "ok   missing feature 14 requested: -8\n";
    assert!(native.contains(refused), "{native}");
    let expected = native
        .replace(refused, "FAIL missing feature 14 requested: 0\n")
        .replace("PASSED, 0 failed", "FAILED, 1 failed");
    assert_eq!(ours, expected, "{log}");
    assert_eq!(code, Some(1), "{log}");
}

/// A driver's memory lies above 4 GiB, where our functions can't reach it yet (deusex-web issue
/// 3571): msvcrt's memcpy into it ends the run, and nothing is written elsewhere.
#[test]
fn stage() {
    let (out, log, code) = direct("stage");
    let line = "msvcrt::memcpy: argument 1 is memory mapped by Vulkan";
    assert!(log.contains(line), "{out}{log}");
    assert_eq!((out.contains("FAIL"), code), (false, Some(2)), "{out}{log}");
}

/// A fault in the driver ends the run with a line that names the command.
#[test]
fn badptr() {
    let (out, log, code) = direct("badptr");
    let lines = log.lines().filter(|l| l.contains("THESEUS_FAIL"));
    let lines: Vec<_> = lines.collect();
    assert_eq!(lines.len(), 1, "{out}{log}");
    assert!(
        lines[0].contains("vkGetPhysicalDeviceMemoryProperties"),
        "{log}"
    );
    assert_ne!(code, Some(0));
}
