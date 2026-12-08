use std::marker::PhantomData;

use crate::{FromABIParam, Memory};

/// Ptr represents a (possibly-unaligned) pointer into win32 memory for a given type `T`,
/// wrapping the zerocopy read/write operations.
pub struct Ptr<T> {
    pub addr: u32,
    _phantom: PhantomData<T>,
}

impl<T> Ptr<T> {
    pub fn new(addr: u32) -> Self {
        Self {
            addr,
            _phantom: PhantomData,
        }
    }

    pub fn advance(&mut self) {
        self.addr += std::mem::size_of::<T>() as u32;
    }
}

impl<T> Ptr<T> {
    /// Whether a whole T at the address is guest memory outside the null page: what `read` and
    /// `write` need (memory never shrinks, so a check up front holds for a later write).
    pub fn valid(&self, memory: &Memory) -> bool {
        self.addr >= 0x1000
            && crate::guest::bytes(memory, self.addr, std::mem::size_of::<T>()).is_some()
    }
}

impl<T: zerocopy::FromBytes> Ptr<T> {
    /// The T at the address; None (logged) in the null page or past the guest memory, where
    /// Windows would raise an access violation (callers fail the call: `guest::bad_pointer`).
    pub fn read(&self, memory: &Memory) -> Option<T> {
        if self.addr < 0x1000 {
            memory.null_ptr(self.addr);
            return None;
        }
        let bytes = crate::guest::bytes(memory, self.addr, std::mem::size_of::<T>())?;
        <T>::read_from_bytes(bytes).ok()
    }
}

impl<T: zerocopy::FromBytes + zerocopy::Immutable + zerocopy::KnownLayout> Ptr<T> {
    pub fn aligned_ref<'a>(&self, memory: &'a Memory) -> &'a T {
        <T>::ref_from_bytes(&memory[self.addr..][..std::mem::size_of::<T>()]).unwrap()
    }
}

impl<T: zerocopy::IntoBytes + zerocopy::Immutable> Ptr<T> {
    /// Store the T at the address; None (nothing written) in the null page or past the guest
    /// memory, as `read`.
    pub fn write(&self, memory: &mut Memory, value: T) -> Option<()> {
        if self.addr < 0x1000 {
            memory.null_ptr(self.addr);
            return None;
        }
        let bytes = crate::guest::bytes_mut(memory, self.addr, std::mem::size_of::<T>())?;
        value.write_to(bytes).ok()
    }
}

impl<T: zerocopy::FromBytes + zerocopy::IntoBytes + zerocopy::Immutable + zerocopy::KnownLayout>
    Ptr<T>
{
    pub fn aligned_mut<'a>(&self, memory: &'a mut Memory) -> &'a mut T {
        <T>::mut_from_bytes(&mut memory[self.addr..][..std::mem::size_of::<T>()]).unwrap()
    }
}

impl<T> std::fmt::Debug for Ptr<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#x}", self.addr)
    }
}

impl<T> FromABIParam for Ptr<T> {
    fn from_abi(val: u32) -> Self {
        Self::new(val)
    }
}
