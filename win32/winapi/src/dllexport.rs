pub struct ABIReturn(u32);

impl ABIReturn {
    pub fn to_abi_return(&self) -> u32 {
        self.0
    }

    /// The result in rax for 64-bit code. Values in the top page (-4096..-1) are
    /// sign-extended: Windows' handle and error results (INVALID_HANDLE_VALUE, pseudo-handles,
    /// LRESULT -1) are 64-bit negatives on x64, which callers compare against, and no address
    /// winapi returns is that high (guest memory stays below 4 GB). Everything else is
    /// zero-extended, like a 32-bit result in eax.
    pub fn to_abi_return64(&self) -> u64 {
        if self.0 >= 0xffff_f000 {
            self.0 as i32 as i64 as u64
        } else {
            self.0 as u64
        }
    }
}

/// Win64 builtin entry: store the four register arguments (rcx, rdx, r8, r9) in the caller's
/// shadow space above the return address, so that every argument, register or stack, is an
/// 8-byte slot at rsp + 8 + 8k, which is also how varargs functions (wsprintfA) walk them.
/// Returns rsp. (Float arguments in xmm0-3 come with SSE support.)
pub fn win64_home(ctx: &mut runtime::Context) -> u32 {
    let sp = ctx.cpu.regs.rsp as u32;
    let regs = &ctx.cpu.regs;
    let home = [regs.rcx, regs.rdx, regs.r8, regs.r9];
    for (k, v) in home.into_iter().enumerate() {
        ctx.memory.write::<u64>(sp + 8 + 8 * k as u32, v);
    }
    sp
}

impl From<u32> for ABIReturn {
    fn from(value: u32) -> Self {
        Self(value)
    }
}

impl From<i32> for ABIReturn {
    fn from(value: i32) -> Self {
        Self(value as u32)
    }
}

impl From<u16> for ABIReturn {
    fn from(value: u16) -> Self {
        Self(value as u32)
    }
}

impl From<i16> for ABIReturn {
    fn from(value: i16) -> Self {
        // Sign-extends, as a function returning SHORT does.
        Self(value as i32 as u32)
    }
}

impl From<bool> for ABIReturn {
    fn from(value: bool) -> Self {
        Self(if value { 1 } else { 0 })
    }
}

impl From<()> for ABIReturn {
    fn from(_: ()) -> Self {
        Self(0)
    }
}

pub trait FromABIParam {
    fn from_abi(val: u32) -> Self;
}

impl FromABIParam for bool {
    fn from_abi(val: u32) -> Self {
        val != 0
    }
}

impl FromABIParam for f32 {
    fn from_abi(val: u32) -> Self {
        f32::from_bits(val)
    }
}

impl FromABIParam for u32 {
    fn from_abi(val: u32) -> Self {
        val
    }
}

impl FromABIParam for i32 {
    fn from_abi(val: u32) -> Self {
        val as Self
    }
}

impl FromABIParam for u16 {
    fn from_abi(val: u32) -> Self {
        val as Self
    }
}

impl<T: TryFrom<u32>> FromABIParam for Result<T, u32> {
    fn from_abi(val: u32) -> Self {
        T::try_from(val).map_err(|_| val)
    }
}

macro_rules! win32flags {
    (pub struct $name:ident $body:tt) => {
        #[derive(
            Copy,
            Clone,
            Default,
            PartialEq,
            Eq,
            bitflags_derive::FlagsDebug,
            zerocopy::FromBytes,
            zerocopy::Immutable,
            zerocopy::IntoBytes,
            zerocopy::KnownLayout,
        )]
        #[repr(transparent)]
        pub struct $name(u32);

        bitflags::bitflags! {
            impl $name: u32 $body
        }

        impl crate::FromABIParam for $name {
            fn from_abi(val: u32) -> Self {
                $name::from_bits(val).unwrap()
            }
        }

        impl TryFrom<u32> for $name {
            type Error = u32;
            fn try_from(val: u32) -> Result<Self, Self::Error> {
                $name::from_bits(val).ok_or(val)
            }
        }
    };
}
pub(crate) use win32flags;
