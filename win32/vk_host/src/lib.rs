//! Vulkan on the host: the loader, one slot for each command, the rules for creating instances and
//! devices, and refusals (deusex-web plans/VULKAN.md). It takes host pointers. A front end is what
//! programs call: it makes its exports with [`for_each_command`], each a call of the function of
//! the same name in [`api`], and implements [`Caller`]. so/ is the one for native programs.
//!
//! Everything about Vulkan itself (types, commands, extensions, what holds a function pointer) is
//! generated from vk.xml: see gen/.

#![cfg(not(target_family = "wasm"))]
// A program's numbers and pointers reach this code: nothing in it may panic on them.
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::expect_used,
        clippy::get_unwrap,
        clippy::indexing_slicing,
        clippy::integer_division,
        clippy::modulo_arithmetic,
        clippy::panic,
        clippy::string_slice,
        clippy::todo,
        clippy::unimplemented,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

pub mod chain;
mod device;
mod hooks;
mod instance;
mod list;
pub mod loader;
mod shader;

/// The generated code. Vulkan's own names and shapes, so these lints say nothing here.
#[allow(
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    unused_imports,
    unused_parens,
    clippy::all,
    clippy::missing_safety_doc,
    // SLOTS by constants, checked when compiled.
    clippy::indexing_slicing
)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/vk.rs"));
}

pub use device::{Cleared, settle_features};
pub use generated::{
    CHAIN, EXTENSIONS, FEATURES, FunctionPointers, LEFT_OUT, NAMES, SLOTS, api, call, cmd, vk,
};

/// A command's number: its place in [`NAMES`] and [`SLOTS`], and in [`for_each_command`]'s order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cmd(pub(crate) u16);

impl Cmd {
    pub fn by_name(name: &str) -> Option<Cmd> {
        let i = NAMES.binary_search(&name).ok()?;
        u16::try_from(i).ok().map(Cmd)
    }

    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    pub fn name(self) -> &'static str {
        NAMES.get(self.index()).copied().unwrap_or("?")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    All,
    /// Native programs, and this crate itself.
    Host,
    /// Windows programs.
    Windows,
}

/// An extension the registry has and this crate can carry.
#[derive(Clone, Copy, Debug)]
pub struct Extension {
    pub name: &'static str,
    pub audience: Audience,
    /// An instance extension, not a device extension.
    pub instance: bool,
}

impl Extension {
    pub fn by_name(name: &str) -> Option<&'static Extension> {
        let i = EXTENSIONS.binary_search_by(|x| x.name.cmp(name)).ok()?;
        EXTENSIONS.get(i)
    }
}

/// The front end: whose program is calling, and how its functions are reached.
pub trait Caller: FunctionPointers {
    /// A native program: it sees the host's own window-system extensions, not Windows's.
    const NATIVE: bool;

    /// The front end's export for a command, as the program calls it: what vkGetInstanceProcAddr and
    /// vkGetDeviceProcAddr return.
    fn entry(&self, cmd: Cmd) -> vk::PFN_vkVoidFunction;

    fn offers(&self, x: &Extension) -> bool {
        match x.audience {
            Audience::All => true,
            Audience::Host => Self::NATIVE,
            Audience::Windows => !Self::NATIVE,
        }
    }
}
