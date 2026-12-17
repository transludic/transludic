//! OUT_DIR/export_kinds.rs and builtin_table.rs over the core's sources and the split-out crates'
//! (win32/winapi/build_scan.rs, keys merged and sorted: the tables the one winapi crate had).

use std::path::{Path, PathBuf};

include!("../winapi/build_scan.rs");

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let win32 = manifest.parent().unwrap();
    let srcs = [win32.join("winapi/src"), win32.join("winapi_d3dx9/src")];
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rerun-if-changed={}",
        win32.join("winapi/build_scan.rs").display()
    );
    for src in &srcs {
        println!("cargo:rerun-if-changed={}", src.display());
    }
    export_kinds(&srcs);
}
