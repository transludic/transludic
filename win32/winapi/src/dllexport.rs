/// ULONG_PTR and the types Windows defines as it: SIZE_T, WPARAM, DWORD_PTR, UINT_PTR. 4 bytes
/// in a 32-bit program, 8 in a 64-bit one, in both directions: as an argument the 32-bit
/// wrapper pops 4 bytes and extends them with zeros and the 64-bit one takes the whole slot; as
/// a result 32-bit code gets the low half in eax and 64-bit code all of rax. (A `u64` would pop
/// 8 bytes, and a `u32` cuts the value in a 64-bit program.) For memory, whose layout depends
/// on the program too, see guest.rs `read_ptr` and `write_ptr`.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Uptr(pub u64);

/// LONG_PTR and the types Windows defines as it: LPARAM, LRESULT, INT_PTR. As `Uptr`, but a
/// 32-bit program's value is extended with its sign.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Iptr(pub i64);

impl Uptr {
    /// The low half: what a 32-bit program has, and an address or handle in either.
    pub fn low(self) -> u32 {
        self.0 as u32
    }
}

impl Iptr {
    /// The low half: what a 32-bit program has, and an address or handle in either.
    pub fn low(self) -> u32 {
        self.0 as u32
    }
}

// The trace prints arguments with {:x?}: the value alone.
impl std::fmt::Debug for Uptr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl std::fmt::Debug for Iptr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl From<u32> for Uptr {
    fn from(value: u32) -> Self {
        Uptr(u64::from(value))
    }
}

impl From<i32> for Iptr {
    fn from(value: i32) -> Self {
        Iptr(i64::from(value))
    }
}

/// A POINT or POINTL passed by value is one 8-byte argument, which a builtin declares as `u64`
/// (two stack words on x86, one register or slot on x64): x in the low half, y in the high.
pub fn point_xy(point: u64) -> (i32, i32) {
    (point as i32, (point >> 32) as i32)
}

/// The 8-byte argument that the POINT (x, y) is when passed by value.
pub fn point_arg(x: i32, y: i32) -> u64 {
    u64::from(x as u32) | u64::from(y as u32) << 32
}

/// A builtin's result: 32 bits, 64 (`__int64`, `__time64_t`), which 32-bit code gets in edx:eax,
/// or a pointer's size (`Uptr`, `Iptr`).
pub struct ABIReturn(Value);

enum Value {
    Bits32(u32),
    Bits64(u64),
    Pointer(u64),
}

impl ABIReturn {
    #[inline]
    pub fn to_abi_return(&self) -> u32 {
        match self.0 {
            Value::Bits32(v) => v,
            Value::Bits64(v) | Value::Pointer(v) => v as u32,
        }
    }

    /// The high half of a 64-bit result (edx for 32-bit code).
    #[inline]
    pub fn high(&self) -> Option<u32> {
        match self.0 {
            Value::Bits64(v) => Some((v >> 32) as u32),
            Value::Bits32(_) | Value::Pointer(_) => None,
        }
    }

    /// The result in rax for 64-bit code. Values in the top page (-4096..-1) are
    /// sign-extended: Windows' handle and error results (INVALID_HANDLE_VALUE, pseudo-handles,
    /// LRESULT -1) are 64-bit negatives on x64, which callers compare against, and no address
    /// winapi returns is that high (guest memory stays below 4 GB). Everything else is
    /// zero-extended, like a 32-bit result in eax. 64-bit and pointer-sized results are
    /// returned whole.
    pub fn to_abi_return64(&self) -> u64 {
        match self.0 {
            Value::Bits64(v) | Value::Pointer(v) => v,
            Value::Bits32(v) if v >= 0xffff_f000 => v as i32 as i64 as u64,
            Value::Bits32(v) => v as u64,
        }
    }
}

/// Win64 builtin entry: store the four register arguments (rcx, rdx, r8, r9) in the caller's
/// shadow space above the return address, so that every argument, register or stack, is an
/// 8-byte slot at rsp + 8 + 8k, which is also how varargs functions (wsprintfA) walk them.
/// Returns rsp. (Float arguments in xmm0-3 come with SSE support.)
#[cfg(feature = "x64")]
pub fn win64_home(ctx: &mut runtime::Context) -> u32 {
    let sp = ctx.cpu64.regs.rsp as u32;
    let regs = &ctx.cpu64.regs;
    let home = [regs.rcx, regs.rdx, regs.r8, regs.r9];
    for (k, v) in home.into_iter().enumerate() {
        ctx.memory.write::<u64>(sp + 8 + 8 * k as u32, v);
    }
    sp
}

/// A 64-bit caller's SIZE_T for an argument marked `#[size_t]` (win32-derive): the value, or
/// `u32::MAX` if it doesn't fit, which no guest block can hold.
#[cfg(feature = "x64")]
#[inline]
pub fn size32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// `#[size_t(nothing)]`: the length of a copy, fill or sort. One of 4 GB or more can't be
/// valid memory, so nothing is done (Windows faults).
#[cfg(feature = "x64")]
#[inline]
pub fn size32_or_nothing(value: u64) -> u32 {
    u32::try_from(value).unwrap_or_else(|_| {
        crate::faked::hit_dyn(
            "differs",
            "msvcrt",
            "a copy, fill or sort of 4 GB or more does nothing (Windows faults)",
        );
        0
    })
}

/// The whole value of the `#[size_t]` argument `k` (from 0) that arrived as `size`, to pass on
/// as a value where saturated sizes must be told apart. It reads the running builtin's argument
/// slot: only in an exported function's own first lines.
#[inline]
pub fn whole_size(ctx: &runtime::Context, k: u32, size: u32) -> u64 {
    if size == u32::MAX && ctx.cpu.long_mode() {
        win64_arg(ctx, k)
    } else {
        u64::from(size)
    }
}

/// The whole 8-byte slot of argument `k` (from 0) of the running Win64 builtin, for a failure
/// path that must tell values apart that `#[size_t]` made the same. Only for long mode.
pub fn win64_arg(ctx: &runtime::Context, k: u32) -> u64 {
    #[cfg(feature = "x64")]
    {
        let at = (ctx.cpu64.regs.rsp as u32).wrapping_add(8u32.wrapping_add(8 * k));
        ctx.memory.read::<u64>(at)
    }
    #[cfg(not(feature = "x64"))]
    {
        let _ = (ctx, k);
        0
    }
}

impl From<u32> for ABIReturn {
    fn from(value: u32) -> Self {
        Self(Value::Bits32(value))
    }
}

impl From<i32> for ABIReturn {
    fn from(value: i32) -> Self {
        Self(Value::Bits32(value as u32))
    }
}

impl From<u16> for ABIReturn {
    fn from(value: u16) -> Self {
        Self(Value::Bits32(value as u32))
    }
}

impl From<i16> for ABIReturn {
    fn from(value: i16) -> Self {
        // Sign-extends, as a function returning SHORT does.
        Self(Value::Bits32(value as i32 as u32))
    }
}

impl From<bool> for ABIReturn {
    fn from(value: bool) -> Self {
        Self(Value::Bits32(if value { 1 } else { 0 }))
    }
}

impl From<()> for ABIReturn {
    fn from(_: ()) -> Self {
        Self(Value::Bits32(0))
    }
}

impl From<u64> for ABIReturn {
    fn from(value: u64) -> Self {
        Self(Value::Bits64(value))
    }
}

impl From<i64> for ABIReturn {
    fn from(value: i64) -> Self {
        (value as u64).into()
    }
}

impl From<Uptr> for ABIReturn {
    fn from(value: Uptr) -> Self {
        Self(Value::Pointer(value.0))
    }
}

impl From<Iptr> for ABIReturn {
    fn from(value: Iptr) -> Self {
        Self(Value::Pointer(value.0 as u64))
    }
}

pub trait FromABIParam: Sized {
    /// Whether `from_abi64` keeps all 8 bytes of the slot.
    const WHOLE: bool = false;

    /// From a 32-bit program's 4 bytes.
    fn from_abi(val: u32) -> Self;

    /// From a 64-bit program's 8-byte slot. A 32-bit value, a handle or an address (all below
    /// 4 GB) is its low half: the convention leaves the upper half undefined for the first.
    fn from_abi64(val: u64) -> Self {
        Self::from_abi(val as u32)
    }
}

impl FromABIParam for Uptr {
    const WHOLE: bool = true;

    fn from_abi(val: u32) -> Self {
        val.into()
    }

    fn from_abi64(val: u64) -> Self {
        Uptr(val)
    }
}

impl FromABIParam for Iptr {
    const WHOLE: bool = true;

    fn from_abi(val: u32) -> Self {
        (val as i32).into()
    }

    fn from_abi64(val: u64) -> Self {
        Iptr(val as i64)
    }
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

#[macro_export]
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

        // A flags argument is the guest's to pass: bits this type doesn't name are ignored (the
        // type's first such call logged with its bits, every one counted as a "flag" fake), never
        // a panic (issue 1600: HeapAlloc's dwFlags 0xd08 from Wine's kernel32 heap.c test).
        // Wine: dlls/ntdll/heap.c heap_get_flags masks HeapAlloc's flags to the ones it handles.
        impl $crate::FromABIParam for $name {
            fn from_abi(val: u32) -> Self {
                let flags = $name::from_bits_truncate(val);
                if flags.bits() != val {
                    // The bit values on this type's first such call; faked! counts every one.
                    static WARNED: std::sync::atomic::AtomicBool =
                        std::sync::atomic::AtomicBool::new(false);
                    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        log::warn!(
                            "{}: unknown flag bits {:#x} ignored (of {:#x})",
                            stringify!($name),
                            val & !flags.bits(),
                            val
                        );
                    }
                    $crate::faked::faked!(
                        kind: "flag",
                        "flags",
                        concat!(stringify!($name), ": unknown bits ignored")
                    );
                }
                flags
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
pub use crate::win32flags;

#[cfg(test)]
#[path = "dllexport_ptr_tests.rs"]
mod ptr_tests;
