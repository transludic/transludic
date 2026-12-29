// provenance: clean (expected output: Wine 12 runs of the probes, probes/*.wine.txt)
//! Probe programs of msvcrt's exception handling and RTTI, run whole under pe-interp: C++
//! throw/catch by type and base class, catch(...), rethrow, a throw out of a catch block,
//! unwinding destructors, dynamic_cast and typeid (msvcrt_cxx1, clang's Visual C++ ABI), and
//! __try/__except/__finally through _except_handler3, Visual C++ 6's __CxxFrameHandler and
//! _EH_prolog (msvcrt_seh1). Each prints what it saw; the expected output is what it printed
//! under Wine 12 (winapi_msvcrt/src/msvcrt/probes/<probe>.wine.txt, recorded by deusex-web's
//! tools/wine_probe.py from tools/wineprobe/<probe>.c|.cpp, which also built the .exe here).

use std::path::PathBuf;
use std::process::Command;

fn probes() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../winapi_msvcrt/src/msvcrt/probes")
}

/// SDL3's library as cargo built it beside the test binary (pe-interp links it dynamically).
fn sdl_dir() -> Option<PathBuf> {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_pe-interp"));
    let build = exe.parent()?.join("build");
    std::fs::read_dir(build).ok()?.flatten().find_map(|e| {
        let d = e.path().join("out/build");
        (e.file_name().to_string_lossy().starts_with("sdl3-sys-")
            && d.join("libSDL3.so.0").exists())
        .then_some(d)
    })
}

/// A line of the logger's (logger/src/lib.rs prints "LEVEL file:line message" to stdout).
fn is_log_line(l: &str) -> bool {
    ["TRACE ", "DEBUG ", "INFO  ", "WARN  ", "ERROR "]
        .iter()
        .any(|p| l.starts_with(p))
}

fn run_probe(name: &str) {
    run_probe_at(name, None);
}

/// With guest calls nested at most `depth` deep as host calls (Context::depth), if any.
fn run_probe_at(name: &str, depth: Option<u32>) {
    let dir = probes();
    let exe = dir.join(format!("{name}.exe"));
    let want = std::fs::read_to_string(dir.join(format!("{name}.wine.txt"))).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pe-interp"));
    cmd.arg(&exe)
        .current_dir(&dir)
        .env("THESEUS_STRICT", "0")
        .env("THESEUS_HEADLESS", "1")
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env("RUST_LOG", "off")
        .env_remove("THESEUS_MAX_DEPTH");
    if let Some(depth) = depth {
        cmd.env("THESEUS_MAX_DEPTH", depth.to_string());
    }
    if let Some(d) = sdl_dir() {
        cmd.env("LD_LIBRARY_PATH", d);
    }
    let out = cmd.output().unwrap();
    let got: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .replace("\r\n", "\n")
        .lines()
        .filter(|l| !l.starts_with("THESEUS_") && !is_log_line(l))
        .map(str::to_string)
        .collect();
    let want: Vec<&str> = want.lines().filter(|l| !l.starts_with("# ")).collect();
    assert_eq!(
        got,
        want,
        "{name} under pe-interp (depth bound {depth:?}, exit {:?}) differs from Wine 12; stderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
            .lines()
            .rev()
            .take(30)
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        out.status.success(),
        "{name} (depth bound {depth:?}): exit {:?}",
        out.status.code()
    );
}

#[test]
fn msvcrt_cxx1() {
    run_probe("msvcrt_cxx1");
}

#[test]
fn msvcrt_seh1() {
    run_probe("msvcrt_seh1");
}

/// Calls refused at a low depth bound go on where Windows sends them, the builtins' among them
/// (a raise, a frame handler): the output is the same.
#[test]
fn msvcrt_probes_at_low_depth_bounds() {
    for depth in [1, 2, 3, 4, 8] {
        for name in ["msvcrt_cxx1", "msvcrt_seh1"] {
            run_probe_at(name, Some(depth));
        }
    }
}
