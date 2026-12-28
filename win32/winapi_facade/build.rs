//! OUT_DIR/export_kinds.rs and builtin_table.rs over the core's sources and the split-out crates'
//! (win32/winapi/build_scan.rs, keys merged and sorted: the tables the one winapi crate had).

use std::path::{Path, PathBuf};

include!("../winapi/build_scan.rs");
include!("leaves.rs");

// vk.xml's commands, as win32/vk_host has them.
#[cfg(feature = "vulkan")]
#[path = "../vk_host/gen/mod.rs"]
#[allow(dead_code)]
mod generator;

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
    export_kinds(&srcs, &vulkan(win32));
}

#[cfg(not(feature = "vulkan"))]
fn vulkan(_: &Path) -> Vec<Row> {
    Vec::new()
}

/// vulkan-1's rows, whose functions a macro makes (win32/vulkan_1). The functions that only
/// vkGet...ProcAddr finds are "vulkan-1::lookup::<name>": no program asks GetProcAddress for that.
#[cfg(feature = "vulkan")]
fn vulkan(win32: &Path) -> Vec<Row> {
    let dir = win32.join("vk_host");
    println!("cargo:rerun-if-changed={}", dir.join("gen").display());
    println!("cargo:rerun-if-changed={}", dir.join("vk.xml").display());
    if std::env::var("CARGO_CFG_TARGET_FAMILY").is_ok_and(|f| f.contains("wasm")) {
        return Vec::new();
    }
    let xml = std::fs::read_to_string(dir.join("vk.xml")).unwrap();
    let registry = generator::registry::Registry::read(&generator::xml::parse(&xml));
    let row = |c: &generator::registry::Command| Row {
        key: format!(
            "vulkan-1::{}{}",
            if c.exported { "" } else { "lookup::" },
            c.name
        ),
        entry32: "vulkan_1::no_entry_stdcall".into(),
        entry64: format!("vulkan_1::win64::{}", c.name),
    };
    registry.commands.values().map(row).collect()
}
