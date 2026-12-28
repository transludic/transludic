//! vulkan-1.dll for 64-bit Windows programs (deusex-web plans/VULKAN.md section 1): each command
//! takes its arguments from the program's registers and stack and goes to vk_host, with the
//! program's pointers as they are. That needs a program whose addresses are the host's; until
//! translated code has that (plans/CORE.md), only pe-interp's direct run does (`host_addresses`).
// provenance-default: clean (Microsoft, "x64 calling convention"; the Vulkan specification and vk.xml)
#![cfg(not(target_family = "wasm"))]
// As vk_host: a program's numbers and pointers reach this code, and nothing in it may panic on them.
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

mod abi;
mod functions;
mod mapped;

use runtime::{Cont, Context};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use vk_host::{Caller, Cmd, NAMES, vk::PFN_vkVoidFunction};

/// The DLL's name in the tables of builtins, and what the names of the functions that only
/// vkGet...ProcAddr finds begin with there: no program can ask GetProcAddress for such a name.
/// (win32/winapi_facade/build.rs writes both.)
pub const DLL: &str = "vulkan-1";
pub const LOOKUP: &str = "lookup::";

/// The program whose call this is.
struct Program;

impl Caller for Program {
    const NATIVE: bool = false;

    fn entry(&self, cmd: Cmd) -> PFN_vkVoidFunction {
        let at = *addresses().get(cmd.index())?;
        // SAFETY: a number that only the program calls; 0 is None.
        unsafe { std::mem::transmute::<usize, PFN_vkVoidFunction>(at as usize) }
    }
}

/// Where the program finds each command, in the order of Cmd. 0: nowhere.
fn addresses() -> &'static [u32] {
    static ADDRESSES: OnceLock<Vec<u32>> = OnceLock::new();
    ADDRESSES.get_or_init(|| {
        let find = |name: &&str| {
            let at = winapi::hooks::lookup_export(DLL, name)
                .or_else(|| winapi::hooks::lookup_export(DLL, &format!("{LOOKUP}{name}")));
            if at.is_none() {
                log::error!("vulkan: {name} has no address in this program");
            }
            at.unwrap_or(0)
        };
        NAMES.iter().map(find).collect()
    })
}

pub use mapped::contains as mapped_by_driver;

static HOST_ADDRESSES: AtomicBool = AtomicBool::new(false);

/// The program's addresses are the host's, so its pointers can go to the driver as they are.
/// (Issue 3571: only the direct run says so. Always true after plans/CORE.md: this goes then.)
pub fn host_addresses() {
    HOST_ADDRESSES.store(true, Relaxed);
}

/// Whether the commands that need no instance yet can be carried out; without them a program gets
/// to no other.
fn possible(name: &str) -> bool {
    let yes = HOST_ADDRESSES.load(Relaxed);
    if !yes {
        log::error!(
            "vulkan: {name} refused: this program's addresses aren't the host's (deusex-web issue 3571)"
        );
    }
    yes
}

const fn is(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut a = a;
    let mut b = b;
    while let ([x, rest @ ..], [y, others @ ..]) = (a, b) {
        if *x != *y {
            return false;
        }
        (a, b) = (rest, others);
    }
    true
}

/// The commands that take no instance, device or what comes from one (the specification, "Command
/// Function Pointers"; vkGetInstanceProcAddr's instance may be null).
const fn is_first(name: &str) -> bool {
    is(name, "vkCreateInstance")
        || is(name, "vkEnumerateInstanceExtensionProperties")
        || is(name, "vkEnumerateInstanceLayerProperties")
        || is(name, "vkEnumerateInstanceVersion")
        || is(name, "vkGetInstanceProcAddr")
}

/// THESEUS_TRACE's rule for this DLL.
static TRACE: AtomicU8 = AtomicU8::new(0);

/// The entries for 64-bit programs, by the commands' names.
#[allow(non_snake_case, clippy::too_many_arguments)]
pub mod win64 {
    use super::abi::{Arguments, Return};
    use super::*;
    use core::ffi::{c_char, c_ulong, c_void};
    use vk_host::vk::*;

    /// vk_host's commands, some of them with `mapped`'s in front.
    mod api {
        pub use crate::mapped::{
            vkAllocateMemory, vkFreeMemory, vkMapMemory, vkMapMemory2KHR, vkUnmapMemory,
            vkUnmapMemory2KHR,
        };
        pub use vk_host::api::*;
    }

    macro_rules! entries {
        ($($name:ident($($p:ident: $t:ty),*) -> $r:ty, $place:ident;)*) => {$(
            pub fn $name(ctx: &mut Context) -> Cont {
                const NAME: &str = stringify!($name);
                let mut arguments = Arguments::of(ctx);
                $(let $p: $t = arguments.next();)*
                let turn = winapi::gil::enter_nolock(NAME);
                if matches!(winapi::trace::get(&TRACE, "vulkan-1"), winapi::trace::Trace::Before) {
                    let r = &ctx.cpu64.regs;
                    log::info!("{NAME}({:x}, {:x}, {:x}, {:x})", r.rcx, r.rdx, r.r8, r.r9);
                }
                let result = if const { is_first(NAME) } && !possible(NAME) {
                    <$r>::REFUSED
                } else {
                    // SAFETY: the program's pointers are the host's, and valid by Vulkan's rules.
                    unsafe { api::$name(&Program, $($p),*) }
                };
                result.put(ctx);
                drop(turn);
                abi::leave(ctx)
            }
        )*};
    }
    vk_host::for_each_command!(entries);
}

/// The entry of every command for a 32-bit program, which doesn't find them (`win64_only` in
/// win32/winapi_facade).
pub fn no_entry_stdcall(_: &mut Context) -> Cont {
    log::error!("a function of vulkan-1 called by a 32-bit program: not possible");
    std::process::exit(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::tests::called;

    /// No driver is asked: the call fails as on a machine whose driver doesn't suit the program.
    #[test]
    fn a_program_with_addresses_of_its_own_gets_no_instance() {
        winapi::trace::init("");
        let mut ctx = called();
        ctx.cpu64.regs.rcx = 0x9000;
        ctx.cpu64.regs.r8 = 0x9100;
        win64::vkCreateInstance(&mut ctx);
        assert_eq!(
            ctx.cpu64.regs.rax as u32 as i32,
            vk_host::vk::VK_ERROR_INCOMPATIBLE_DRIVER
        );
        assert_eq!(ctx.memory.read::<u64>(0x9100), 0);
        let mut ctx = called();
        ctx.cpu64.regs.rax = 1;
        win64::vkGetInstanceProcAddr(&mut ctx);
        assert_eq!(ctx.cpu64.regs.rax, 0);
    }
}
