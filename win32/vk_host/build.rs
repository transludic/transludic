//! Writes $OUT_DIR/vk.rs from vk.xml, the Khronos registry as Vulkan 1.3.275 has it.

#[path = "gen/mod.rs"]
mod generator;

use generator::{emit, registry::Registry, xml};
use std::path::Path;

fn main() {
    println!("cargo::rerun-if-changed=vk.xml");
    println!("cargo::rerun-if-changed=gen");
    println!("cargo::rerun-if-changed=build.rs");
    let var = |v| std::env::var(v).unwrap_or_else(|_| panic!("cargo sets {v}"));
    let xml = Path::new(&var("CARGO_MANIFEST_DIR")).join("vk.xml");
    let text = std::fs::read_to_string(&xml).unwrap_or_else(|e| panic!("{}: {e}", xml.display()));
    let out = Path::new(&var("OUT_DIR")).join("vk.rs");
    let code = emit::emit(&Registry::read(&xml::parse(&text)));
    std::fs::write(&out, code).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
}
