//! The generator: from the Vulkan registry (vk.xml, committed here) to Rust. build.rs runs it for
//! the crate; tests/layout.rs compiles the same files to check its numbers against the C headers.

pub mod emit;
pub mod layout;
pub mod registry;
pub mod xml;
