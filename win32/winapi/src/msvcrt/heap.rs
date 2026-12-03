//! malloc and friends, on the process heap. Blocks are 16-byte aligned, as x64 msvcrt
//! guarantees (compilers use aligned SSE moves on them): each one is carved out of a heap
//! block, with the heap block's address and the requested size in the 8 bytes before it.

use runtime::Context;

use crate::kernel32;

/// Allocate `size` bytes, 16-byte aligned; 0 (errno ENOMEM) if the heap can't.
pub(super) fn alloc(ctx: &mut Context, size: u32) -> u32 {
    let raw = size.checked_add(16).and_then(|total| {
        kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, total)
    });
    let Some(raw) = raw else {
        super::set_errno(ctx, super::ENOMEM);
        return 0;
    };
    // The heap's blocks are 8-byte aligned: 8 or 16 bytes of room before the aligned address.
    let p = (raw + 8 + 15) & !15;
    ctx.memory.write::<u32>(p - 8, raw);
    ctx.memory.write::<u32>(p - 4, size);
    p
}

pub(super) fn size_of(ctx: &Context, p: u32) -> u32 {
    ctx.memory.read::<u32>(p - 4)
}

pub(super) fn release(ctx: &mut Context, p: u32) {
    if p != 0 {
        let raw = ctx.memory.read::<u32>(p - 8);
        kernel32::lock().process_heap.free(&mut ctx.memory, raw);
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn malloc(ctx: &mut Context, size: u32) -> u32 {
    alloc(ctx, size)
}

#[win32_derive::dllexport(cdecl)]
pub fn calloc(ctx: &mut Context, count: u32, size: u32) -> u32 {
    let Some(total) = count.checked_mul(size) else {
        super::set_errno(ctx, super::ENOMEM);
        return 0;
    };
    let p = alloc(ctx, total);
    if p != 0 {
        ctx.memory[p..][..total as usize].fill(0);
    }
    p
}

#[win32_derive::dllexport(cdecl)]
pub fn free(ctx: &mut Context, p: u32) {
    release(ctx, p);
}

/// msvcrt: realloc(p, 0) frees p and returns NULL.
#[win32_derive::dllexport(cdecl)]
pub fn realloc(ctx: &mut Context, p: u32, size: u32) -> u32 {
    if p == 0 {
        return alloc(ctx, size);
    }
    if size == 0 {
        release(ctx, p);
        return 0;
    }
    let old = size_of(ctx, p);
    let q = alloc(ctx, size);
    if q != 0 {
        let n = old.min(size) as usize;
        ctx.memory
            .bytes
            .copy_within(p as usize..p as usize + n, q as usize);
        release(ctx, p);
    }
    q
}

#[win32_derive::dllexport(cdecl)]
pub fn _msize(ctx: &mut Context, p: u32) -> u32 {
    size_of(ctx, p)
}

#[win32_derive::dllexport(cdecl)]
pub fn _strdup(ctx: &mut Context, s: u32) -> u32 {
    if s == 0 {
        return 0;
    }
    let bytes = ctx.memory.read_cstr(s).to_vec();
    let p = alloc(ctx, bytes.len() as u32 + 1);
    ctx.memory[p..][..bytes.len()].copy_from_slice(&bytes);
    ctx.memory.write::<u8>(p + bytes.len() as u32, 0);
    p
}
