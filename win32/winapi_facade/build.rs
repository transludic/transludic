//! OUT_DIR/export_kinds.rs and builtin_table.rs over the core's sources and the split-out crates'
//! (win32/winapi/build_scan.rs, keys merged and sorted: the tables the one winapi crate had).

use std::path::{Path, PathBuf};

include!("../winapi/build_scan.rs");
include!("leaves.rs");

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let win32 = manifest.parent().unwrap();
    // The core's src first, then each split-out crate's, in LEAF_CRATES order. An explicit list,
    // not every win32/winapi_* on disk: rerun-if-changed on win32/ itself would rerun this for
    // any file below it.
    let mut seen = std::collections::HashSet::new();
    for c in std::iter::once("winapi").chain(LEAF_CRATES.iter().copied()) {
        assert!(
            seen.insert(c),
            "leaves.rs: {c} is listed twice (or is the core): each crate once"
        );
    }
    let srcs: Vec<PathBuf> = std::iter::once("winapi")
        .chain(LEAF_CRATES.iter().copied())
        .map(|c| win32.join(c).join("src"))
        .collect();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=leaves.rs");
    println!(
        "cargo:rerun-if-changed={}",
        win32.join("winapi/build_scan.rs").display()
    );
    for src in &srcs {
        println!("cargo:rerun-if-changed={}", src.display());
    }
    export_kinds(&srcs);
}
