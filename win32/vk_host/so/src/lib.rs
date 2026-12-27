//! The front end for native programs: vk_host's commands under the loader's names. A native
//! program's functions are the host's own, so its allocators and callbacks go through as they are.
#![cfg(not(target_family = "wasm"))]
#![allow(non_snake_case, clippy::missing_safety_doc, clippy::too_many_arguments)]
// As vk_host itself.
#![deny(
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
)]

use core::ffi::{c_char, c_ulong, c_void};
use vk_host::{Caller, Cmd, FunctionPointers, NAMES, api, vk::*};

struct Native;

macro_rules! pass {
    ($($name:ident)*) => {
        impl FunctionPointers for Native {
            $(unsafe fn $name(&self, _: Cmd, p: *const $name) -> Result<*const $name, VkResult> {
                Ok(p)
            })*
        }
    };
}
pass! {
    VkAllocationCallbacks
    VkDebugReportCallbackCreateInfoEXT
    VkDebugUtilsMessengerCreateInfoEXT
    VkDeviceDeviceMemoryReportCreateInfoEXT
    VkDirectDriverLoadingInfoLUNARG
    VkDirectDriverLoadingListLUNARG
}

impl Caller for Native {
    const NATIVE: bool = true;

    fn entry(&self, cmd: Cmd) -> PFN_vkVoidFunction {
        ENTRIES.get(cmd.index()).copied()
    }
}

macro_rules! one {
    (export $name:ident($($p:ident: $t:ty),*) -> $r:ty) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name($($p: $t),*) -> $r {
            unsafe { api::$name(&Native, $($p),*) }
        }
    };
    (lookup $name:ident($($p:ident: $t:ty),*) -> $r:ty) => {
        unsafe extern "system" fn $name($($p: $t),*) -> $r {
            unsafe { api::$name(&Native, $($p),*) }
        }
    };
}

macro_rules! exports {
    ($($name:ident($($p:ident: $t:ty),*) -> $r:ty, $place:ident;)*) => {
        $(one! { $place $name($($p: $t),*) -> $r })*
        /// In the order of Cmd.
        static ENTRIES: [unsafe extern "system" fn(); NAMES.len()] = [
            // SAFETY: the pointer's type is changed; it is called with the right one.
            $(unsafe {
                core::mem::transmute::<
                    unsafe extern "system" fn($($t),*) -> $r,
                    unsafe extern "system" fn(),
                >($name)
            }),*
        ];
    };
}
vk_host::for_each_command!(exports);

/// vk_host's messages go to standard error: the programs' own output is compared.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        eprintln!("{} {}", r.level(), r.args());
    }
    fn flush(&self) {}
}

extern "C" fn start() {
    if log::set_logger(&Stderr).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// Runs when the library is loaded.
#[used]
#[cfg_attr(target_os = "linux", unsafe(link_section = ".init_array"))]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
static START: extern "C" fn() = start;
