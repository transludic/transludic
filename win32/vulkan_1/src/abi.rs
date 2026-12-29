//! Microsoft's x64 calling convention, for functions whose pointers are the host's: the first four
//! arguments in rcx, rdx, r8, r9, or xmm0 to 3 by the same count for floats; the others in 8-byte
//! slots of the stack; the result in rax.

use runtime::{Cont, Context};
use vk_host::vk::{PFN_vkVoidFunction, VK_ERROR_INCOMPATIBLE_DRIVER};

/// The arguments of the function the program just called, one after another.
pub struct Arguments<'a> {
    ctx: &'a Context,
    n: u32,
}

impl<'a> Arguments<'a> {
    #[inline(always)]
    pub fn of(ctx: &'a Context) -> Self {
        Arguments { ctx, n: 0 }
    }

    #[inline(always)]
    pub fn next<T: Argument>(&mut self) -> T {
        let regs = &self.ctx.cpu64.regs;
        let n = self.n;
        self.n = n.wrapping_add(1);
        let slot = match n {
            0 => regs.rcx,
            1 => regs.rdx,
            2 => regs.r8,
            3 => regs.r9,
            // Behind the return address.
            _ => {
                let at = regs
                    .rsp
                    .wrapping_add(8)
                    .wrapping_add(u64::from(n).wrapping_mul(8));
                self.ctx.memory.read::<u64>(at as u32)
            }
        };
        let float = match self.ctx.cpu64.xmm.get(n as usize) {
            Some(x) if n < 4 => *x as u64,
            _ => slot,
        };
        T::of(slot, float)
    }
}

/// A parameter's type: from its slot, or, for a float, from the register or slot that holds one.
pub trait Argument {
    fn of(slot: u64, float: u64) -> Self;
}

macro_rules! arguments {
    ($($t:ty)*) => {$(
        impl Argument for $t {
            #[inline(always)]
            fn of(slot: u64, _: u64) -> Self {
                // (The upper half of a 32-bit value's slot means nothing.)
                slot as Self
            }
        }
    )*};
}
arguments! { u8 u16 u32 u64 usize i32 i64 }

impl Argument for f32 {
    #[inline(always)]
    fn of(_: u64, float: u64) -> Self {
        f32::from_bits(float as u32)
    }
}

impl<T> Argument for *const T {
    #[inline(always)]
    fn of(slot: u64, _: u64) -> Self {
        slot as usize as *const T
    }
}

impl<T> Argument for *mut T {
    #[inline(always)]
    fn of(slot: u64, _: u64) -> Self {
        slot as usize as *mut T
    }
}

pub trait Return: Sized {
    /// What a command that can't be carried out returns.
    const REFUSED: Self;
    fn rax(self) -> Option<u64>;

    #[inline(always)]
    fn put(self, ctx: &mut Context) {
        if let Some(v) = self.rax() {
            ctx.cpu64.regs.rax = v;
        }
    }
}

impl Return for () {
    const REFUSED: () = ();
    fn rax(self) -> Option<u64> {
        None
    }
}

/// VkResult.
impl Return for i32 {
    const REFUSED: i32 = VK_ERROR_INCOMPATIBLE_DRIVER;
    fn rax(self) -> Option<u64> {
        Some(u64::from(self as u32))
    }
}

impl Return for u32 {
    const REFUSED: u32 = 0;
    fn rax(self) -> Option<u64> {
        Some(u64::from(self))
    }
}

impl Return for u64 {
    const REFUSED: u64 = 0;
    fn rax(self) -> Option<u64> {
        Some(self)
    }
}

impl Return for PFN_vkVoidFunction {
    const REFUSED: Self = None;
    fn rax(self) -> Option<u64> {
        Some(self.map_or(0, |f| f as usize as u64))
    }
}

/// Back to the program, which takes its arguments off the stack itself.
#[inline(always)]
pub fn leave(ctx: &mut Context) -> Cont {
    let sp = ctx.cpu64.regs.rsp;
    let to = ctx.memory.read::<u64>(sp as u32);
    ctx.cpu64.regs.rsp = sp.wrapping_add(8);
    ctx.indirect32(to as u32)
}

#[cfg(test)]
#[path = "tests_abi.rs"]
pub mod tests;
