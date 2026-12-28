//! Guest memory at guest-controlled addresses and lengths, without panicking: a range that
//! isn't wholly inside the guest memory (or crosses a guest-fold boundary) is None, for the
//! caller to fail as Windows' function would (an error code, NULL) instead of indexing past
//! the memory. (On Windows such a range is an access violation inside the function, which
//! programs don't rely on; Wine's functions mostly check the pointers they're handed.)

use runtime::{Context, Memory};

pub const ERROR_NOACCESS: u32 = 998;

/// A call handed a guest pointer it can't use (the null page, or past the guest memory): on
/// Windows, and in Wine's plain `*out = x` stores, an access violation inside the function; the
/// NT kernel's checks of user buffers fail the call with STATUS_ACCESS_VIOLATION instead
/// (ReadFile: FALSE, ERROR_NOACCESS). We have no guest access-violation path, so every such call
/// fails like the kernel's check: the caller returns its failure value after this sets
/// ERROR_NOACCESS. Logged per call site (its first 3 hits, then at powers of two) and counted
/// as one faked feature: a game that wraps such a call in SEH and relies on the exception
/// would behave differently; if telemetry ever shows one, a guest access-violation path is the
/// real fix (coordinator, 2026-12-08).
#[cold]
#[track_caller]
pub fn bad_pointer(call: &str, addr: u32) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static SITES: Mutex<Option<HashMap<(&'static str, u32), u64>>> = Mutex::new(None);
    let at = std::panic::Location::caller();
    let n = {
        let mut sites = SITES.lock().unwrap_or_else(|e| e.into_inner());
        let n = sites
            .get_or_insert_with(HashMap::new)
            .entry((at.file(), at.line()))
            .or_insert(0);
        *n = n.saturating_add(1);
        *n
    };
    if n <= 3 || n.is_power_of_two() {
        log::warn!(
            "{call}: bad guest pointer {addr:#x} (hit {n} at {at}): the call fails with ERROR_NOACCESS"
        );
    }
    crate::faked::faked!(
        "guest",
        "bad guest pointer: the call fails with ERROR_NOACCESS instead of an access violation (SEH around it isn't run)"
    );
    crate::last_error::set_last_error(ERROR_NOACCESS);
}

/// The `len` bytes at guest address `addr`, if all of them are guest memory.
pub fn bytes<'m>(mem: &'m Memory, addr: u32, len: usize) -> Option<&'m [u8]> {
    let start = range(addr, len)?;
    mem.bytes.get(start..start.checked_add(len)?)
}

/// The bytes of the NUL-terminated string at guest address `addr` (without the NUL); None for
/// NULL or a string that runs to the end of guest memory unterminated (where Windows faults).
pub fn cstr<'m>(mem: &'m Memory, addr: u32) -> Option<&'m [u8]> {
    if addr == 0 {
        return None;
    }
    let start = range(addr, 1)?;
    let rest = mem.bytes.get(start..)?;
    let nul = rest.iter().position(|&b| b == 0)?;
    rest.get(..nul)
}

/// How many of `count` 16-byte RECTs from guest address `rects` lie in guest memory (0 for a
/// NULL `rects`): a rect list a program passes is read no further than the memory goes. Rects
/// dropped that way are a bad pointer (logged by bad_pointer, where Windows would fault).
#[track_caller]
pub fn rect_count_in_memory(mem: &Memory, rects: u32, count: u32) -> u32 {
    if rects == 0 {
        return 0;
    }
    // (Guest addresses fold onto the memory's bytes: the room is from the folded index.)
    let room = (mem.bytes.len() as u64).saturating_sub(u64::from(runtime::fold(rects))) >> 4;
    let n = count.min(u32::try_from(room).unwrap_or(u32::MAX));
    if n < count {
        bad_pointer("rect list", rects.wrapping_add(n.wrapping_mul(16)));
    }
    n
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
            if !src.is_empty() {
                runtime::tso_bulk_release();
            }
            // (The same length, by bytes_mut.)
            for (d, s) in dst.iter_mut().zip(src) {
                *d = *s;
            }
            true
        }
        None => false,
    }
}

/// `write_bytes` to a pointer a program handed in: false (nothing written) in the null page too
/// (user_bytes_mut).
pub fn write_user(mem: &mut Memory, addr: u32, src: &[u8]) -> bool {
    if addr < NULL_PAGE_END && !src.is_empty() {
        return false;
    }
    write_bytes(mem, addr, src)
}

/// Copy `src` and a terminating nul to guest address `addr`; false (nothing written) if they
/// don't fit.
pub fn write_cstr(mem: &mut Memory, addr: u32, src: &[u8]) -> bool {
    let Some(dst) = src
        .len()
        .checked_add(1)
        .and_then(|n| bytes_mut(mem, addr, n))
    else {
        return false;
    };
    runtime::tso_bulk_release();
    // (dst is one byte longer than src: the text, then the nul the chain's end leaves.)
    for (d, s) in dst.iter_mut().zip(src.iter().chain(std::iter::once(&0))) {
        *d = *s;
    }
    true
}

/// `bytes` for a pointer a program handed in: None in the null page too (unless `len` is 0),
/// where Windows faults (NULL, or a small integer passed as a pointer), as Ptr refuses it.
pub fn user_bytes<'m>(mem: &'m Memory, addr: u32, len: usize) -> Option<&'m [u8]> {
    if addr < NULL_PAGE_END && len != 0 {
        return None;
    }
    bytes(mem, addr, len)
}

/// `bytes_mut` for a pointer a program handed in: None in the null page too (unless `len` is 0).
pub fn user_bytes_mut<'m>(mem: &'m mut Memory, addr: u32, len: usize) -> Option<&'m mut [u8]> {
    if addr < NULL_PAGE_END && len != 0 {
        return None;
    }
    bytes_mut(mem, addr, len)
}

/// The end of the null page: no program pointer points below it.
pub const NULL_PAGE_END: u32 = 0x1000;

/// Set the `len` bytes at guest address `addr` to `byte`; false (nothing written) if they aren't
/// all guest memory, or are in the null page (user_bytes_mut).
pub fn fill(mem: &mut Memory, addr: u32, len: usize, byte: u8) -> bool {
    match user_bytes_mut(mem, addr, len) {
        Some(dst) => {
            if len != 0 {
                runtime::tso_bulk_release();
            }
            dst.fill(byte);
            true
        }
        None => false,
    }
}

/// Copy `len` bytes from guest address `src` to guest address `dst` (memmove: the ranges may
/// overlap); false (nothing written) if either range isn't all guest memory, or is in the null
/// page (user_bytes).
pub fn copy(mem: &mut Memory, dst: u32, src: u32, len: usize) -> bool {
    if dst < NULL_PAGE_END && len != 0 {
        return false;
    }
    // Both ranges checked, then moved within the memory: no host buffer (a realloc of a
    // 200 MB block mustn't allocate and copy twice on the host).
    if user_bytes(mem, src, len).is_none() || bytes(mem, dst, len).is_none() {
        return false;
    }
    let (Some(s), Some(d)) = (range(src, len), range(dst, len)) else {
        return false;
    };
    let Some(end) = s.checked_add(len) else {
        return false;
    };
    if len != 0 {
        runtime::tso_bulk_release();
    }
    mem.bytes.copy_within(s..end, d);
    if len != 0 {
        runtime::tso_bulk_acquire();
    }
    true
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

/// sizeof(void *) in the running program: 4, or 8 in a 64-bit one.
#[inline]
pub fn ptr_size(ctx: &Context) -> u32 {
    if ctx.cpu.long_mode() { 8 } else { 4 }
}

/// The pointer-sized value (a pointer, SIZE_T, handle) at a program's pointer `at`; None if it
/// isn't all guest memory, or is in the null page. A 32-bit program's is extended with zeros.
pub fn read_ptr(ctx: &Context, at: u32) -> Option<u64> {
    user_bytes(&ctx.memory, at, ptr_size(ctx) as usize)?;
    Some(if ctx.cpu.long_mode() {
        ctx.memory.read::<u64>(at)
    } else {
        u64::from(ctx.memory.read::<u32>(at))
    })
}

/// Write a pointer-sized value at a program's pointer `at` (a 32-bit program gets the low
/// half); false (nothing written) if it isn't all guest memory, or is in the null page.
pub fn write_ptr(ctx: &mut Context, at: u32, value: u64) -> bool {
    if user_bytes(&ctx.memory, at, ptr_size(ctx) as usize).is_none() {
        return false;
    }
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u64>(at, value);
    } else {
        ctx.memory.write::<u32>(at, value as u32);
    }
    true
}

/// A handle as a 64-bit program has it. Windows defines INVALID_HANDLE_VALUE and the
/// pseudo-handles as small negative numbers and the predefined registry keys as
/// (HKEY)(ULONG_PTR)(LONG)0x80000000 and up (winreg.h): their upper half is all ones. Every
/// other handle is extended with zeros.
pub fn handle64(handle: u32) -> u64 {
    if handle >= 0xffff_f000 || (0x8000_0000..=0x8000_0060).contains(&handle) {
        handle as i32 as i64 as u64
    } else {
        u64::from(handle)
    }
}

/// `write_ptr` of a handle (`handle64`).
pub fn write_handle(ctx: &mut Context, at: u32, handle: u32) -> bool {
    write_ptr(ctx, at, handle64(handle))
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
        assert!(fill(&mut ctx.memory, 0x2000, 2, 7));
        assert_eq!(ctx.memory.read::<[u8; 3]>(0x2000), [7, 7, b'c']);
        assert!(!fill(&mut ctx.memory, end - 1, 2, 7));
        assert!(copy(&mut ctx.memory, 0x2001, 0x2000, 2));
        assert_eq!(ctx.memory.read::<[u8; 3]>(0x2000), [7, 7, 7]);
        assert!(!copy(&mut ctx.memory, 0x2000, end - 1, 2));
        assert!(!copy(&mut ctx.memory, end - 1, 0x2000, 2));
        // The null page: refused for a nonempty range.
        assert!(!fill(&mut ctx.memory, 0, 1, 7));
        assert!(!copy(&mut ctx.memory, 0x10, 0x2000, 1));
        assert!(!copy(&mut ctx.memory, 0x2000, 0xfff, 1));
        assert!(user_bytes(&ctx.memory, 0, 0).is_some());
        assert!(user_bytes(&ctx.memory, 0xfff, 1).is_none());
        assert!(user_bytes_mut(&mut ctx.memory, 0x1000, 1).is_some());
        assert!(!write_user(&mut ctx.memory, 0x800, b"a"));
        assert!(write_user(&mut ctx.memory, 0x1000, b"a"));
    }
}
