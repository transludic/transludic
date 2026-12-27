//! OVERLAPPED (minwinbase.h) in guest memory, in the layout of the running program. Internal
//! (the I/O's NTSTATUS) and InternalHigh (its byte count) are ULONG_PTR; Offset, OffsetHigh and
//! hEvent follow them (Microsoft's "OVERLAPPED structure (minwinbase.h)"):
//!
//! | | Internal | InternalHigh | Offset | OffsetHigh | hEvent | size |
//! |---|---|---|---|---|---|---|
//! | 32-bit | +0 | +4 | +8 | +12 | +16 | 20 |
//! | 64-bit | +0 | +8 | +16 | +20 | +24 | 32 |

use runtime::Context;

/// The OVERLAPPED at an address of the guest's.
#[derive(Clone, Copy)]
pub(crate) struct Overlapped {
    addr: u32,
    /// The bytes of a ULONG_PTR.
    ptr: u32,
}

impl Overlapped {
    pub(crate) fn new(ctx: &Context, addr: u32) -> Self {
        Overlapped {
            addr,
            ptr: if ctx.cpu.long_mode() { 8 } else { 4 },
        }
    }

    /// The field `n` bytes past Internal and InternalHigh.
    fn after_internal(self, n: u32) -> u32 {
        self.addr
            .wrapping_add(self.ptr.wrapping_mul(2).wrapping_add(n))
    }

    /// Internal's low 32 bits: the NTSTATUS.
    pub(crate) fn status(self, ctx: &Context) -> u32 {
        ctx.memory.read::<u32>(self.addr)
    }

    /// InternalHigh's low 32 bits: the byte count (a DWORD to every caller).
    pub(crate) fn transferred(self, ctx: &Context) -> u32 {
        ctx.memory.read::<u32>(self.addr.wrapping_add(self.ptr))
    }

    /// Offset | OffsetHigh << 32.
    pub(crate) fn offset(self, ctx: &Context) -> u64 {
        ctx.memory.read::<u32>(self.after_internal(0)) as u64
            | (ctx.memory.read::<u32>(self.after_internal(4)) as u64) << 32
    }

    /// hEvent. (A handle is 32 bits wide here, in either layout.)
    pub(crate) fn event(self, ctx: &Context) -> u32 {
        ctx.memory.read::<u32>(self.after_internal(8))
    }

    /// The IO_STATUS_BLOCK of a finished operation: InternalHigh = `bytes`, then Internal =
    /// `status`, last: a thread that polls it reads the rest once it isn't STATUS_PENDING. In
    /// the 64-bit layout InternalHigh is written whole, of Internal only the low half that holds
    /// the NTSTATUS.
    pub(crate) fn set_result(self, ctx: &mut Context, status: u32, bytes: u32) {
        let high = self.addr.wrapping_add(self.ptr);
        if self.ptr == 8 {
            ctx.memory.write::<u64>(high, u64::from(bytes));
        } else {
            ctx.memory.write::<u32>(high, bytes);
        }
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        ctx.memory.write::<u32>(self.addr, status);
    }
}
