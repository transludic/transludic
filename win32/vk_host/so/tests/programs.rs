//! The acceptance programs (programs/*.c, ticket 3490) on Mesa's software driver, once linked with
//! the system's Vulkan loader and once with this library: the same output, but for the one line
//! where vk_host lets a missing feature through on purpose.
//! Needs cc, libvulkan-dev, libx11-dev, mesa-vulkan-drivers. No window is opened.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Command;

const DRIVER: &str = "/usr/share/vulkan/icd.d/lvp_icd.json";

/// cargo puts the library beside this test.
fn library_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    assert!(dir.join("libvk_host_so.so").exists(), "not in {dir:?}");
    dir.into()
}

/// Output, messages, and whether it succeeded.
fn run(name: &str, ours: bool) -> (String, String, bool) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    let exe = dir.join(format!("{name}-{}", if ours { "ours" } else { "native" }));
    let mut cc = Command::new("cc");
    cc.args(["-std=gnu11", "-O1", "-w", "-o"]).arg(&exe);
    cc.arg(source.join(format!("{name}.c")));
    if ours {
        let lib = library_dir();
        cc.arg("-L").arg(&lib).arg("-lvk_host_so");
        cc.arg(format!("-Wl,-rpath,{}", lib.display()));
    } else {
        cc.arg("-lvulkan");
    }
    let out = cc.args(["-lX11", "-lpthread"]).output().expect("cc runs");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name}: {err}");

    assert!(Path::new(DRIVER).exists(), "no software driver: {DRIVER}");
    let mut c = Command::new(&exe);
    c.env("VK_DRIVER_FILES", DRIVER).env("VT_HEADLESS", "1");
    for v in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "VK_INSTANCE_LAYERS",
        "LD_LIBRARY_PATH",
    ] {
        c.env_remove(v);
    }
    let out = c.output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (text(out.stdout), text(out.stderr), out.status.success())
}

fn same(name: &str) -> String {
    let (native, _, ok) = run(name, false);
    assert!(ok, "{name} fails on the system's loader:\n{native}");
    let (ours, log, ok) = run(name, true);
    assert_eq!(ours, native, "{log}");
    assert!(ok, "{log}");
    log
}

#[test]
fn info() {
    let log = same("info");
    let told = log.contains("the program is told 1.3.275");
    assert!(told || !log.contains("has version 1.4"), "{log}");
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
fn threads() {
    same("threads");
}

#[test]
fn triangle() {
    same("triangle");
}

#[test]
fn window() {
    same("window");
}

/// Feature 14 is depthBounds, which the software driver lacks. Asked for, the driver refuses it, and
/// vk_host creates the device without: the program counts that as a failure.
#[test]
fn refuse() {
    let (native, _, ok) = run("refuse", false);
    assert!(ok, "refuse fails on the system's loader:\n{native}");
    let refused = "ok   missing feature 14 requested: -8\n";
    assert!(native.contains(refused), "{native}");
    let expected = native
        .replace(refused, "FAIL missing feature 14 requested: 0\n")
        .replace("PASSED, 0 failed", "FAILED, 1 failed");
    let (ours, log, ok) = run("refuse", true);
    assert_eq!(ours, expected, "{log}");
    assert!(!ok);
    // Nothing is refused in silence.
    for said in [
        "vkCreateInstance: extension VK_VT_no_such_extension refused",
        "vkCreateDevice: extension VK_VT_no_such_extension refused",
        "lacks one of the layers [\"VK_VT_no_such_extension\"]",
        "vkCreateInstance: structure type 2131899478 in the chain is unknown here, passed on",
        "refused, this device lacks: ",
        "the device has no depthBounds, which the program enables: created without",
        "the program looks up vkNoSuchFunction, a function not known here",
    ] {
        assert!(log.contains(said), "not logged: {said}\n{log}");
    }
}
