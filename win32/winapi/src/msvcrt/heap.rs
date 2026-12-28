//! malloc and friends, on the process heap. Blocks are 16-byte aligned, as x64 msvcrt
//! guarantees (compilers use aligned SSE moves on them): each one is carved out of a heap
//! block, with the heap block's address and the requested size in the 8 bytes before it.

use runtime::Context;

use crate::{Uptr, kernel32};

/// Allocate `size` bytes, 16-byte aligned; 0 (errno ENOMEM) if the heap can't.
pub(super) fn alloc(ctx: &mut Context, size: u32) -> u32 {
    alloc_or(ctx, size, |ctx| {
        super::set_errno(ctx, super::ENOMEM);
        // 64-bit msvcrt also leaves the heap's error (testdata/huge_sizes.w64.wine.txt
        // "malloc huge: 0, last error 8, errno 12").
        if ctx.cpu.long_mode() {
            kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        }
    })
}

const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;

/// What calloc and realloc leave when the heap can't give the block. A 64-bit program gets the
/// heap's error alone, errno unchanged (testdata/huge_sizes.w64.wine.txt "calloc 1 huge: 0,
/// last error 8, errno 0", "realloc huge: 0, last error 8, errno 0"); a 32-bit one errno.
fn no_block(ctx: &mut Context) {
    if ctx.cpu.long_mode() {
        kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
    } else {
        super::set_errno(ctx, super::ENOMEM);
    }
}

#[inline(always)]
fn alloc_or(ctx: &mut Context, size: u32, failed: fn(&mut Context)) -> u32 {
    let raw = size.checked_add(16).and_then(|total| {
        kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, total)
    });
    let Some(raw) = raw else {
        failed(ctx);
        return 0;
    };
    // The heap's blocks are 8-byte aligned: 8 or 16 bytes of room before the aligned address.
    let p = raw.wrapping_add(8 + 15) & !15;
    ctx.memory.write::<u32>(p.wrapping_sub(8), raw);
    ctx.memory.write::<u32>(p.wrapping_sub(4), size);
    p
}

pub(super) fn size_of(ctx: &Context, p: u32) -> u32 {
    ctx.memory.read::<u32>(p.wrapping_sub(4))
}

pub(super) fn release(ctx: &mut Context, p: u32) {
    if p != 0 {
        let raw = ctx.memory.read::<u32>(p - 8);
        kernel32::lock().process_heap.free(&mut ctx.memory, raw);
    }
}

/// `alloc` with an alignment of the program's choosing (a power of two or 0, 16 at least), in
/// the same kind of block, so that `release` and `size_of` serve it too.
fn alloc_aligned(ctx: &mut Context, size: u64, alignment: u64) -> u32 {
    if alignment != 0 && !alignment.is_power_of_two() {
        super::set_errno(ctx, super::EINVAL);
        return 0;
    }
    let alignment = alignment.max(16);
    // Room for the 8-byte header and for moving up to the next boundary.
    let total = size
        .checked_add(alignment)
        .and_then(|n| n.checked_add(8))
        .and_then(|n| u32::try_from(n).ok());
    let raw = total.and_then(|total| {
        kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, total)
    });
    let Some(raw) = raw else {
        super::set_errno(ctx, super::ENOMEM);
        return 0;
    };
    // (Both fit 32 bits, as their sum does.)
    let (size, mask) = (size as u32, (alignment as u32).wrapping_sub(1));
    let p = raw.wrapping_add(8).wrapping_add(mask) & !mask;
    ctx.memory.write::<u32>(p.wrapping_sub(8), raw);
    ctx.memory.write::<u32>(p.wrapping_sub(4), size);
    p
}

/// _aligned_malloc: EINVAL and NULL unless `alignment` is a power of two or 0 (as malloc's 16:
/// Microsoft's msvcr71 and Wine's, tests_aligned.rs).
// Wine: its recorded behaviour, as msvcr71.dll 7.10's (msvcr71_aligned probe, tests_aligned.rs).
#[win32_derive::dllexport(cdecl)]
pub fn _aligned_malloc(ctx: &mut Context, size: Uptr, alignment: Uptr) -> u32 {
    alloc_aligned(ctx, size.0, alignment.0)
}

// Wine: its recorded behaviour, as msvcr71.dll 7.10's (msvcr71_aligned probe, tests_aligned.rs).
#[win32_derive::dllexport(cdecl)]
pub fn _aligned_free(ctx: &mut Context, p: u32) {
    release(ctx, p);
}

/// _aligned_realloc: NULL allocates, size 0 frees; a failure leaves the block as it was.
// Wine: its recorded behaviour, as msvcr71.dll 7.10's (msvcr71_aligned probe, tests_aligned.rs).
#[win32_derive::dllexport(cdecl)]
pub fn _aligned_realloc(ctx: &mut Context, p: u32, size: Uptr, alignment: Uptr) -> u32 {
    if p == 0 {
        return alloc_aligned(ctx, size.0, alignment.0);
    }
    if size.0 == 0 {
        release(ctx, p);
        return 0;
    }
    let old = size_of(ctx, p);
    let q = alloc_aligned(ctx, size.0, alignment.0);
    if q != 0 {
        let n = u64::from(old).min(size.0) as u32 as usize;
        if !crate::guest::copy(&mut ctx.memory, q, p, n) {
            log::error!("_aligned_realloc: block {p:#x}+{n:#x} isn't guest memory");
        }
        release(ctx, p);
    }
    q
}

// Wine: its recorded behaviour (kernel32/testdata/huge_sizes{,.w64}.wine.txt "malloc huge").
#[win32_derive::dllexport(cdecl)]
pub fn malloc(ctx: &mut Context, #[size_t] size: u32) -> u32 {
    alloc(ctx, size)
}

// Wine: dlls/msvcrt/heap.c calloc: count * size overflowing is NULL with ENOMEM; otherwise a
// HEAP_ZERO_MEMORY block, NULL when the heap can't give one.
#[win32_derive::dllexport(cdecl)]
pub fn calloc(ctx: &mut Context, #[size_t] count: u32, #[size_t] size: u32) -> u32 {
    let Some(total) = count.checked_mul(size) else {
        // A 64-bit product that doesn't wrap is only too large for the heap (the recording's
        // "calloc 1 huge"); one that does is refused with errno ("calloc whose product wraps").
        if ctx.cpu.long_mode()
            && crate::win64_arg(ctx, 0)
                .checked_mul(crate::win64_arg(ctx, 1))
                .is_some()
        {
            kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        } else {
            super::set_errno(ctx, super::ENOMEM);
        }
        return 0;
    };
    let p = alloc_or(ctx, total, no_block);
    // (alloc's block is the heap's, guest memory: a range outside it is a heap bug, failed as
    // a full heap.)
    if p != 0 && !crate::guest::fill(&mut ctx.memory, p, total as usize, 0) {
        log::error!("calloc: block {p:#x}+{total:#x} isn't guest memory");
        release(ctx, p);
        super::set_errno(ctx, super::ENOMEM);
        return 0;
    }
    p
}

#[win32_derive::dllexport(cdecl)]
pub fn free(ctx: &mut Context, p: u32) {
    release(ctx, p);
}

/// _get_heap_handle: returns the CRT heap handle, distinct from GetProcessHeap()
/// (MSDN: _get_heap_handle; msvcrt tests heap.c:512).
// Wine: dlls/msvcrt/heap.c _get_heap_handle
#[win32_derive::dllexport(cdecl)]
pub fn _get_heap_handle(ctx: &mut Context) -> u32 {
    if let Some(&h) = super::state().blocks.get("crt_heap") {
        return h;
    }
    let mut h = kernel32::HeapCreate(ctx, 0, 0x1000, 0);
    if h == 0 {
        h = super::galloc(ctx, 16);
    }
    super::state().blocks.insert("crt_heap", h);
    h
}

/// msvcrt: realloc(p, 0) frees p and returns NULL.
// Wine: its recorded behaviour (kernel32/testdata/huge_sizes{,.w64}.wine.txt "realloc huge").
#[win32_derive::dllexport(cdecl)]
pub fn realloc(ctx: &mut Context, p: u32, #[size_t] size: u32) -> u32 {
    if p == 0 {
        return alloc(ctx, size);
    }
    if size == 0 {
        release(ctx, p);
        return 0;
    }
    let old = size_of(ctx, p);
    let q = alloc_or(ctx, size, no_block);
    if q != 0 {
        let n = old.min(size) as usize;
        ctx.memory
            .bytes
            .copy_within(p as usize..p as usize + n, q as usize);
        release(ctx, p);
    }
    q
}

// Wine: dlls/msvcrt/heap.c _msize (HeapSize of the block; -1 when HeapSize fails). _msize(NULL)
// faults in Microsoft's msvcrt 6.00 and msvcr71 7.10 and in Wine (tools/wineprobe/
// msvcrt_retro_minor2 stops there); here it's -1 without reading below address 0 (issue 0920).
#[win32_derive::dllexport(cdecl)]
pub fn _msize(ctx: &mut Context, p: u32) -> u32 {
    if p == 0 {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "_msize(NULL): -1 (Microsoft's runtimes and Wine fault)"
        );
        return u32::MAX;
    }
    size_of(ctx, p)
}

#[win32_derive::dllexport(cdecl)]
pub fn _strdup(ctx: &mut Context, s: u32) -> u32 {
    if s == 0 {
        return 0;
    }
    let bytes = ctx.memory.read_cstr(s).to_vec();
    let p = alloc(ctx, bytes.len() as u32 + 1);
    // Wine: dlls/msvcrt/string.c _strdup copies only when malloc succeeded: NULL (errno ENOMEM,
    // set by alloc) otherwise. (It wrote the copy at address 0 then.)
    if p == 0 {
        return 0;
    }
    if !crate::guest::write_cstr(&mut ctx.memory, p, &bytes) {
        log::error!("_strdup: block {p:#x} isn't guest memory");
        release(ctx, p);
        super::set_errno(ctx, super::ENOMEM);
        return 0;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full heap: Wine's _strdup copies only when malloc succeeded (string.c), returning NULL
    /// (it wrote the copy at address 0); calloc is NULL (heap.c: msvcrt_heap_alloc's NULL), and
    /// a block it does give is zeroed.
    #[test]
    fn full_heap_is_null() {
        crate::test_util::in_own_process(concat!(module_path!(), "::full_heap_is_null"), || {
            let mut ctx = crate::test_util::context();
            kernel32::init_state(0x40_0000, 0..0);
            kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x1000);
            let long = vec![b'a'; 0x1800];
            assert!(crate::guest::write_cstr(&mut ctx.memory, 0x2000, &long));
            assert_eq!(_strdup(&mut ctx, 0x2000), 0);
            assert!(
                ctx.memory
                    .bytes
                    .get(..16)
                    .is_some_and(|b| b.iter().all(|&x| x == 0))
            );
            assert_eq!(calloc(&mut ctx, 0x800, 2), 0);
            assert_eq!(calloc(&mut ctx, 0x1_0000, 0x1_0000), 0);
            let m = malloc(&mut ctx, 0x20);
            assert!(crate::guest::fill(&mut ctx.memory, m, 0x20, 0x5a));
            free(&mut ctx, m);
            let p = calloc(&mut ctx, 0x10, 2);
            assert_ne!(p, 0);
            assert!(
                crate::guest::bytes(&ctx.memory, p, 0x20)
                    .is_some_and(|b| b.iter().all(|&x| x == 0))
            );
            assert!(crate::guest::write_cstr(&mut ctx.memory, 0x2000, b"abc"));
            let q = _strdup(&mut ctx, 0x2000);
            assert_ne!(q, 0);
            assert_eq!(ctx.memory.read::<[u8; 4]>(q), *b"abc\0");
        });
    }
}
