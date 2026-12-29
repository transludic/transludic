//! Copies of what a driver tells a function of the program, in the program's own memory. The
//! driver's lies above 4 GB. The program's code reaches it, but gives it to functions of ours
//! (`strlen`, `sprintf`), which take 32-bit addresses until plans/CORE.md (issue 3674).

use core::ffi::{CStr, c_char, c_void};
use runtime::Context;
use vk_host::chain;
use winapi::{Ptr, guest, kernel32};

/// Structures and strings, their pointers to each other as offsets.
#[derive(Default)]
pub struct Low {
    bytes: Vec<u8>,
    /// Where a pointer is, and what it points to.
    pointers: Vec<(usize, usize)>,
    /// Something copied lies above 4 GB. A message of the program's own does not
    /// (vkSubmitDebugUtilsMessageEXT): it stays the structure that the program sent.
    pub above: bool,
}

impl Low {
    /// Copies `size` bytes; the copy's place, on a multiple of 8.
    ///
    /// # Safety
    /// They are there.
    unsafe fn add(&mut self, p: *const c_void, size: usize) -> usize {
        self.above |= u32::try_from(p as u64).is_err();
        self.bytes.resize(self.bytes.len().next_multiple_of(8), 0);
        let at = self.bytes.len();
        let from = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), size) };
        self.bytes.extend_from_slice(from);
        at
    }

    /// Copies a structure or an array of `n`. None: there is nothing.
    ///
    /// # Safety
    /// `p` is null or points to them.
    pub unsafe fn array<T>(&mut self, p: *const T, n: u32) -> Option<usize> {
        if p.is_null() || n == 0 {
            return None;
        }
        Some(unsafe { self.add(p.cast(), size_of::<T>().saturating_mul(n as usize)) })
    }

    /// Copies a string, unless there is none or it is the program's own.
    ///
    /// # Safety
    /// `p` is null or a string.
    pub unsafe fn string(&mut self, p: *const c_char) -> Option<usize> {
        if u32::try_from(p as u64).is_ok() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(p) }.to_bytes_with_nul();
        Some(unsafe { self.add(s.as_ptr().cast(), s.len()) })
    }

    /// The pointer at `at` in a copy points to the copy at `to`; None leaves it as the driver set
    /// it.
    pub fn point(&mut self, at: usize, to: Option<usize>) {
        self.pointers.extend(to.map(|to| (at, to)));
    }

    /// Copies an array of `n` structures with a name each, for the pointer at `at` in a copy:
    /// `offset` is where a structure has its name.
    ///
    /// # Safety
    /// `p` is null or points to them.
    pub unsafe fn named<T>(
        &mut self,
        at: usize,
        p: *const T,
        n: u32,
        offset: usize,
        name: fn(&T) -> *const c_char,
    ) {
        let Some(array) = (unsafe { self.array(p, n) }) else {
            return;
        };
        self.point(at, Some(array));
        let list = unsafe { std::slice::from_raw_parts(p, n as usize) };
        for (i, t) in list.iter().enumerate() {
            let to = unsafe { self.string(name(t)) };
            let place = size_of::<T>().saturating_mul(i).saturating_add(offset);
            self.point(array.saturating_add(place), to);
        }
    }

    /// Copies the pNext chain of the structure copied to `at`. It ends before a structure of
    /// unknown size, which stays the driver's.
    ///
    /// # Safety
    /// `next` is the chain.
    pub unsafe fn chain(&mut self, mut at: usize, next: *const c_void) {
        for node in unsafe { chain::nodes(next.cast()) } {
            let Some((_, size)) = chain::known(unsafe { (*node).sType }) else {
                return;
            };
            let copy = unsafe { self.add(node.cast(), size) };
            // (pNext is the second member of each, after sType.)
            self.point(at.saturating_add(8), Some(copy));
            at = copy;
        }
    }

    /// Puts it in the program's memory. None: there is no room.
    pub fn place(mut self, ctx: &mut Context) -> Option<Placed> {
        let size = u32::try_from(self.bytes.len()).ok()?;
        let heap = kernel32::GetProcessHeap(ctx);
        let none = kernel32::HEAP_FLAGS::empty();
        let base = kernel32::HeapAlloc(ctx, heap, none, size);
        if base == 0 {
            return None;
        }
        let placed = Placed(base);
        for (at, to) in self.pointers {
            let address = placed.address(to).to_le_bytes();
            let place = self.bytes.get_mut(at..).and_then(|b| b.first_chunk_mut());
            if let Some(p) = place {
                *p = address;
            }
        }
        if !guest::write_bytes(&mut ctx.memory, base, &self.bytes) {
            placed.free(ctx);
            return None;
        }
        Some(placed)
    }
}

/// A block of the process heap.
pub struct Placed(u32);

impl Placed {
    pub fn address(&self, at: usize) -> u64 {
        u64::from(self.0).saturating_add(at as u64)
    }

    pub fn free(self, ctx: &mut Context) {
        let heap = kernel32::GetProcessHeap(ctx);
        kernel32::HeapFree(ctx, heap, 0, Ptr::new(self.0));
    }
}
