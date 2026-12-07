//! Guest memory at guest-controlled addresses and lengths, without panicking: a range that
//! isn't wholly inside the guest memory (or crosses a guest-fold boundary) is None, for the
//! caller to fail as Windows' function would (an error code, NULL) instead of indexing past
//! the memory. (On Windows such a range is an access violation inside the function, which
//! programs don't rely on; Wine's functions mostly check the pointers they're handed.)

use runtime::Memory;

/// The `len` bytes at guest address `addr`, if all of them are guest memory.
pub fn bytes<'m>(mem: &'m Memory, addr: u32, len: usize) -> Option<&'m [u8]> {
    let start = range(addr, len)?;
    mem.bytes.get(start..start.checked_add(len)?)
}

/// The `len` bytes at guest address `addr`, writable, if all of them are guest memory.
pub fn bytes_mut<'m>(mem: &'m mut Memory, addr: u32, len: usize) -> Option<&'m mut [u8]> {
    let start = range(addr, len)?;
    mem.bytes.get_mut(start..start.checked_add(len)?)
}

/// Copy `src` to guest address `addr`; false (nothing written) if it doesn't fit.
pub fn write_bytes(mem: &mut Memory, addr: u32, src: &[u8]) -> bool {
    match bytes_mut(mem, addr, src.len()) {
        Some(dst) => {
            // (The same length, by bytes_mut.)
            for (d, s) in dst.iter_mut().zip(src) {
                *d = *s;
            }
            true
        }
        None => false,
    }
}

/// Where `addr` is in the guest memory's bytes, if `len` bytes from it fold to one range.
fn range(addr: u32, len: usize) -> Option<usize> {
    let len32 = u32::try_from(len).ok()?;
    if !runtime::folds_contiguous(addr, len32) {
        return None;
    }
    addr.checked_add(len32.saturating_sub(1))?;
    Some(runtime::fold(addr) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inside the memory: the bytes; past its end, or wrapping past 4 GB: None.
    #[test]
    fn ranges() {
        let mut ctx = crate::test_util::context();
        let end = ctx.memory.bytes.len() as u32;
        assert_eq!(bytes(&ctx.memory, 0x2000, 4).map(|b| b.len()), Some(4));
        assert!(bytes(&ctx.memory, end - 4, 4).is_some());
        assert!(bytes(&ctx.memory, end - 3, 4).is_none());
        assert!(bytes(&ctx.memory, u32::MAX, 2).is_none());
        assert!(bytes(&ctx.memory, end, 0).is_some_and(|b| b.is_empty()));
        assert!(write_bytes(&mut ctx.memory, 0x2000, b"abc"));
        assert_eq!(ctx.memory.read::<[u8; 3]>(0x2000), *b"abc");
        assert!(!write_bytes(&mut ctx.memory, end - 2, b"abc"));
    }
}
