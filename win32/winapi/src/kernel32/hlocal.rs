// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The moveable-memory functions are Wine's (LocalAlloc, LocalFree, LocalLock, LocalReAlloc,
// LocalUnlock, GlobalAlloc, GlobalUnlock, GlobalReAlloc, GlobalFlags, LocalFlags, LocalHandle,
// LocalSize), ported; the handle table's
// storage (heap chunks) is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/memory.c:
//   Copyright 1997 Alexandre Julliard
// Wine 12.0-rc1 dlls/kernel32/heap.c:
//   Copyright 1995, 1996 Alexandre Julliard
//   Copyright 1996 Huw Davies
//   Copyright 1998 Ulrich Weigand
//! Moveable memory: GlobalAlloc/LocalAlloc with GMEM_MOVEABLE (LMEM_MOVEABLE) hand back a handle,
//! not the block. As on Windows (and Wine), the handle is the address of the `ptr` field of an
//! 8-byte entry in a handle table, so `*(void **)handle` is the block: the entry's first WORD
//! holds its flags (used, moveable, discardable, discarded, DDE-shared) and its third byte the
//! lock count. A handle is 4 mod 8; a fixed block (a process heap block) is 8-aligned, which is
//! how every function tells them apart. GlobalLock returns the block; GlobalReAlloc moves the
//! block and keeps the handle; a 0-byte moveable block is "discarded" (no block, ptr NULL).
//! The table is made of chunks of the process heap, taken as moveable blocks need entries, up to
//! MAX_MEM_HANDLES entries in use (Wine's limit).
// Ported functions carry their own provenance markers.

use super::heap::{heap_alloc, heap_realloc};
use super::{HEAP_FLAGS, lock};
use crate::gil::lock_audit::{self, RankedMutexGuard};
use runtime::Context;
use std::collections::BTreeMap;
use std::sync::Mutex;

const MEM_FLAG_USED: u16 = 1;
const MEM_FLAG_MOVEABLE: u16 = 2;
const MEM_FLAG_DISCARDABLE: u16 = 4;
const MEM_FLAG_DISCARDED: u16 = 8;
const MEM_FLAG_DDESHARE: u16 = 0x8000;

/// The handle table's size in entries (Wine's MAX_MEM_HANDLES).
pub(super) const MAX_MEM_HANDLES: u32 = 0x10000;
const ENTRY: u32 = 8;

const LMEM_MOVEABLE: u32 = 0x2;
const LMEM_ZEROINIT: u32 = 0x40;
const LMEM_MODIFY: u32 = 0x80;
const LMEM_DISCARDABLE: u32 = 0xf00;
const GMEM_DISCARDABLE: u32 = 0x100;
const GMEM_DISCARDED: u32 = 0x4000;
const GMEM_DDESHARE: u32 = 0x2000;
const GMEM_INVALID_HANDLE: u32 = 0x8000;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_LOCKED: u32 = 158;
const ERROR_DISCARDED: u32 = 157;

/// The table: chunks of CHUNK entries taken from the process heap as needed (Windows XP keeps
/// its handle table in the process heap too; Wine VirtualAllocs MAX_MEM_HANDLES entries at
/// once), the freed entries, and the live handles.
#[derive(Default)]
struct Table {
    /// Each chunk's first entry (8 bytes into its heap block, so no entry is a block's start).
    chunks: Vec<u32>,
    /// Entries never used yet in the last chunk: the next one and the chunk's end.
    bump: u32,
    end: u32,
    free: Vec<u32>,
    live: std::collections::BTreeSet<u32>,
}

/// Entries per chunk.
pub(super) const CHUNK: u32 = 512;
/// A chunk's entries, and its heap block (8 bytes more: no entry starts the block).
const CHUNK_BYTES: u32 = CHUNK * ENTRY;
const CHUNK_BLOCK: u32 = CHUNK_BYTES + ENTRY;
/// The most chunks: MAX_MEM_HANDLES entries. A literal (the implicit-panic gate flags the
/// division); tests_hlocal asserts the relation.
pub(super) const MAX_CHUNKS: usize = 128; // MAX_MEM_HANDLES (0x10000) / CHUNK (512)

/// Moveable handle table + block-owner map, protected by a single ranked mutex (`HLOCAL`, rank 39
/// < `KERNEL32` 40 < `HEAP_SHELL` 50) so lock counts, handle flags, realloc moves, and free/owner
/// updates are atomic across concurrent `Global*`/`Local*` calls (H24, H25).
struct HLocal {
    table: Option<Table>,
    /// The moveable blocks' handles by block (Wine keeps the handle in the block's heap user value,
    /// RtlSetUserValueHeap): LocalHandle's answer for a moveable block.
    owner: BTreeMap<u32, u32>,
}

static STATE: Mutex<HLocal> = Mutex::new(HLocal {
    table: None,
    owner: BTreeMap::new(),
});

fn hlocal_lock() -> RankedMutexGuard<HLocal> {
    let audit = lock_audit::push(lock_audit::HLOCAL, "kernel32::HLOCAL");
    RankedMutexGuard::new(STATE.lock().unwrap_or_else(|e| e.into_inner()), audit)
}

/// Block `p` is no longer handle `h`'s: its owner entry goes, unless `p` (freed behind our back
/// and handed out again) now belongs to another handle.
fn drop_owner_locked(hl: &mut HLocal, p: u32, h: u32) {
    if hl.owner.get(&p) == Some(&h) {
        hl.owner.remove(&p);
    }
}

/// A new process: no table, no moveable blocks.
pub(crate) fn reset() {
    let mut hl = hlocal_lock();
    hl.table = None;
    hl.owner.clear();
}

fn rd32(ctx: &Context, at: u32) -> u32 {
    crate::guest::bytes(&ctx.memory, at, 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

fn wr32(ctx: &mut Context, at: u32, v: u32) {
    crate::guest::write_bytes(&mut ctx.memory, at, &v.to_le_bytes());
}

fn flags_of(ctx: &Context, mem: u32) -> u16 {
    rd32(ctx, mem) as u16
}

fn set_flags(ctx: &mut Context, mem: u32, flags: u16) {
    crate::guest::write_bytes(&mut ctx.memory, mem, &flags.to_le_bytes());
}

fn lock_of(ctx: &Context, mem: u32) -> u8 {
    (rd32(ctx, mem) >> 16) as u8
}

fn set_lock(ctx: &mut Context, mem: u32, n: u8) {
    crate::guest::write_bytes(&mut ctx.memory, mem.wrapping_add(2), &[n]);
}

fn ptr_of(ctx: &Context, mem: u32) -> u32 {
    rd32(ctx, mem.wrapping_add(4))
}

fn set_ptr(ctx: &mut Context, mem: u32, p: u32) {
    wr32(ctx, mem.wrapping_add(4), p);
}

/// The used entry whose handle `h` is (Wine's unsafe_mem_from_HLOCAL): 4 mod 8, in the table,
/// marked used.
// provenance: wine-port dlls/kernelbase/memory.c [unsafe_mem_from_HLOCAL] (LGPL-2.1-or-later)
fn mem_from_handle_locked(hl: &HLocal, ctx: &Context, h: u32) -> Option<u32> {
    if h & (2 * 4 - 1) != 4 {
        return None;
    }
    let mem = h.wrapping_sub(4);
    (in_table_locked(hl, mem) && flags_of(ctx, mem) & MEM_FLAG_USED != 0).then_some(mem)
}

/// `addr` lies in the handle table (a used entry or a freed one).
fn in_table_locked(hl: &HLocal, addr: u32) -> bool {
    hl.table
        .as_ref()
        .is_some_and(|t| t.chunks.iter().any(|&c| addr.wrapping_sub(c) < CHUNK_BYTES))
}

/// `h` as a fixed block's pointer (Wine's unsafe_ptr_from_HLOCAL): 8-aligned and not NULL.
// provenance: wine-port dlls/kernelbase/memory.c [unsafe_ptr_from_HLOCAL] (LGPL-2.1-or-later)
fn ptr_from_handle(h: u32) -> Option<u32> {
    (h != 0 && h & (2 * 4 - 1) == 0).then_some(h)
}

/// `p` is an allocated block of the process heap (Wine: HeapValidate).
fn heap_block(ctx: &Context, p: u32) -> bool {
    lock().process_heap.is_live(&ctx.memory, p)
}

/// A free entry (zeroed), a new chunk taken from the process heap if need be; None when the
/// table has MAX_MEM_HANDLES entries in use or the heap is full.
fn alloc_entry_locked(hl: &mut HLocal, ctx: &mut Context) -> Option<u32> {
    let mem = {
        let t = hl.table.get_or_insert_with(Table::default);
        if let Some(mem) = t.free.pop() {
            Some(mem)
        } else if t.bump < t.end {
            let mem = t.bump;
            t.bump = t.bump.wrapping_add(ENTRY);
            Some(mem)
        } else {
            None
        }
    };
    let mem = match mem {
        Some(mem) => mem,
        None => {
            if hl.table.as_ref().map_or(0, |t| t.chunks.len()) >= MAX_CHUNKS {
                return None;
            }
            let state = lock();
            let block = heap_alloc(
                &state.process_heap,
                &mut ctx.memory,
                HEAP_FLAGS::ZERO_MEMORY,
                CHUNK_BLOCK,
            );
            drop(state);
            if block == 0 {
                return None;
            }
            let first = block.wrapping_add(ENTRY);
            let t = hl.table.get_or_insert_with(Table::default);
            t.chunks.push(first);
            t.bump = first.wrapping_add(ENTRY);
            t.end = first.wrapping_add(CHUNK_BYTES);
            first
        }
    };
    wr32(ctx, mem, 0);
    wr32(ctx, mem.wrapping_add(4), 0);
    if let Some(t) = hl.table.as_mut() {
        t.live.insert(mem.wrapping_add(4));
    }
    Some(mem)
}

/// Entry `mem` is free again: its first DWORD becomes the next free entry's address (8-aligned,
/// so the entry no longer reads as used), as Wine's next_free; its block pointer NULL.
fn free_entry_locked(hl: &mut HLocal, ctx: &mut Context, mem: u32) {
    let next = hl
        .table
        .as_ref()
        .map_or(0, |t| t.free.last().copied().unwrap_or(t.bump));
    wr32(ctx, mem, next);
    set_ptr(ctx, mem, 0);
    if let Some(t) = hl.table.as_mut() {
        t.live.remove(&mem.wrapping_add(4));
        t.free.push(mem);
    }
}

fn heap_flags(flags: u32) -> HEAP_FLAGS {
    if flags & LMEM_ZEROINIT != 0 {
        HEAP_FLAGS::ZERO_MEMORY
    } else {
        HEAP_FLAGS::empty()
    }
}

/// LocalAlloc (GlobalAlloc's DDESHARE aside): a fixed block's pointer, or a moveable block's
/// handle (a 0-byte one discarded, with no block).
// Wine: dlls/kernelbase/memory.c LocalAlloc
// provenance: wine-port dlls/kernelbase/memory.c [LocalAlloc] (LGPL-2.1-or-later)
pub(crate) fn local_alloc(ctx: &mut Context, flags: u32, size: u32) -> u32 {
    let mut hl = hlocal_lock();
    local_alloc_locked(&mut hl, ctx, flags, size)
}

fn local_alloc_locked(hl: &mut HLocal, ctx: &mut Context, flags: u32, size: u32) -> u32 {
    if flags & LMEM_MOVEABLE == 0 {
        let state = lock();
        let p = heap_alloc(
            &state.process_heap,
            &mut ctx.memory,
            heap_flags(flags),
            size,
        );
        drop(state);
        if p != 0 {
            hl.owner.remove(&p);
        }
        return p;
    }
    if size > i32::MAX as u32 {
        super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    }
    let Some(mem) = alloc_entry_locked(hl, ctx) else {
        super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    };
    let handle = mem.wrapping_add(4);
    let mut f = MEM_FLAG_USED | MEM_FLAG_MOVEABLE;
    if flags & LMEM_DISCARDABLE != 0 {
        f |= MEM_FLAG_DISCARDABLE;
    }
    set_ptr(ctx, mem, 0);
    if size == 0 {
        f |= MEM_FLAG_DISCARDED;
    } else {
        let state = lock();
        let p = heap_alloc(
            &state.process_heap,
            &mut ctx.memory,
            heap_flags(flags),
            size,
        );
        drop(state);
        if p == 0 {
            free_entry_locked(hl, ctx, mem);
            super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        }
        hl.owner.insert(p, handle);
        set_ptr(ctx, mem, p);
    }
    set_flags(ctx, mem, f);
    set_lock(ctx, mem, 0);
    handle
}

/// GlobalAlloc: LocalAlloc, a fixed 0-byte block being 1 byte, GMEM_DDESHARE kept.
// Wine: dlls/kernelbase/memory.c GlobalAlloc
// provenance: wine-port dlls/kernelbase/memory.c [GlobalAlloc] (LGPL-2.1-or-later)
pub(crate) fn global_alloc(ctx: &mut Context, flags: u32, size: u32) -> u32 {
    let size = if flags & LMEM_MOVEABLE == 0 && size == 0 {
        1
    } else {
        size
    };
    let mut hl = hlocal_lock();
    let h = local_alloc_locked(&mut hl, ctx, flags, size);
    if flags & GMEM_DDESHARE != 0
        && let Some(mem) = mem_from_handle_locked(&hl, ctx, h)
    {
        let f = flags_of(ctx, mem) | MEM_FLAG_DDESHARE;
        set_flags(ctx, mem, f);
    }
    h
}

/// LocalFree/GlobalFree: NULL on success, the handle with ERROR_INVALID_HANDLE when it is
/// neither a heap block nor a moveable handle.
// Wine: dlls/kernelbase/memory.c LocalFree
// provenance: wine-port dlls/kernelbase/memory.c [LocalFree] (LGPL-2.1-or-later)
pub(crate) fn local_free(ctx: &mut Context, h: u32) -> u32 {
    let mut hl = hlocal_lock();
    if let Some(p) = ptr_from_handle(h) {
        let state = lock();
        let heap = state.process_heap.lock();
        if heap.is_live(&ctx.memory, p) {
            // H25: remove owner BEFORE freeing `p` so a concurrent allocation reusing `p`
            // never has its new owner entry wiped out.
            hl.owner.remove(&p);
            heap.free(&mut ctx.memory, p);
            return 0;
        }
    }
    if let Some(mem) = mem_from_handle_locked(&hl, ctx, h) {
        let p = ptr_of(ctx, mem);
        if p != 0 && lock().process_heap.is_refused() {
            // Microsoft's GlobalFree: the handle and an error when the block can't be freed.
            // (The process heap after a panic under its lock: heap/owner.rs.)
            super::set_last_error(ERROR_INVALID_HANDLE);
            return h;
        }
        if p != 0 {
            drop_owner_locked(&mut hl, p, h);
            let _ = lock().process_heap.free_live(&mut ctx.memory, p);
        }
        free_entry_locked(&mut hl, ctx, mem);
        return 0;
    }
    if h != 0 {
        super::set_last_error(ERROR_INVALID_HANDLE);
    }
    h
}

/// LocalLock/GlobalLock: a fixed block's pointer as it is (NULL if it can't be read); a
/// moveable block's pointer with its lock count up (saturating), NULL with ERROR_DISCARDED for
/// a discarded one; NULL with ERROR_INVALID_HANDLE for anything else.
// Wine: dlls/kernelbase/memory.c LocalLock
// provenance: wine-port dlls/kernelbase/memory.c [LocalLock] (LGPL-2.1-or-later)
pub(crate) fn local_lock(ctx: &mut Context, h: u32) -> u32 {
    if h == 0 {
        return 0;
    }
    if let Some(p) = ptr_from_handle(h) {
        // Wine reads a byte of it under an exception handler: an unreadable one is NULL.
        return if crate::guest::bytes(&ctx.memory, p, 1).is_some() {
            p
        } else {
            0
        };
    }
    let hl = hlocal_lock();
    let Some(mem) = mem_from_handle_locked(&hl, ctx, h) else {
        // (A freed handle is in the table: NULL with ERROR_INVALID_HANDLE, as Wine.)
        if !in_table_locked(&hl, h) && crate::guest::bytes(&ctx.memory, h, 1).is_some() {
            // A readable address 4 mod 8 that isn't a handle (a resource's data, say, which
            // programs GlobalLock as Win16 had them do): Wine and Windows' heap give NULL;
            // here it stays the pointer it was before moveable handles existed.
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "GlobalLock/LocalLock of a readable address 4 mod 8 that is no handle: the address (Windows: NULL, ERROR_INVALID_HANDLE)"
            );
            return h;
        }
        super::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    let p = ptr_of(ctx, mem);
    if p == 0 {
        super::set_last_error(ERROR_DISCARDED);
        return 0;
    }
    let n = lock_of(ctx, mem);
    set_lock(ctx, mem, n.saturating_add(1));
    p
}

/// LocalUnlock: a fixed block isn't locked (FALSE, ERROR_NOT_LOCKED); a moveable block's count
/// goes down, TRUE while it stays locked (NO_ERROR when it reaches 0), FALSE with
/// ERROR_NOT_LOCKED when it wasn't; anything else ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/memory.c LocalUnlock
// provenance: wine-port dlls/kernelbase/memory.c [LocalUnlock] (LGPL-2.1-or-later)
pub(crate) fn local_unlock(ctx: &mut Context, h: u32) -> bool {
    let hl = hlocal_lock();
    local_unlock_locked(&hl, ctx, h)
}

fn local_unlock_locked(hl: &HLocal, ctx: &mut Context, h: u32) -> bool {
    if ptr_from_handle(h).is_some() {
        super::set_last_error(ERROR_NOT_LOCKED);
        return false;
    }
    let Some(mem) = mem_from_handle_locked(hl, ctx, h) else {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let n = lock_of(ctx, mem);
    if n == 0 {
        super::set_last_error(ERROR_NOT_LOCKED);
        return false;
    }
    set_lock(ctx, mem, n.saturating_sub(1));
    if n == 1 {
        super::set_last_error(0);
    }
    n > 1
}

/// GlobalUnlock: TRUE for a fixed block (any value 0 mod 8, last error untouched); a moveable
/// handle's LocalUnlock; TRUE with ERROR_INVALID_HANDLE for a 4-mod-8 value that is no live
/// handle (a freed handle, a stray value, resource data); else LocalUnlock's FALSE,
/// ERROR_INVALID_HANDLE (Wine).
// Wine: dlls/kernel32/heap.c GlobalUnlock
// provenance: wine-port dlls/kernel32/heap.c [GlobalUnlock] (LGPL-2.1-or-later)
pub(crate) fn global_unlock(ctx: &mut Context, h: u32) -> bool {
    if ptr_from_handle(h).is_some() {
        return true;
    }
    if h == 0 {
        // Windows' rule for values 0 mod 8 (kernel32/tests/heap.c 1662-1664: invalid_ptr is
        // TRUE, last error untouched); NULL is one, so TRUE as well. Wine differs here:
        // unsafe_ptr_from_HLOCAL(NULL) is NULL, so its LocalUnlock gives FALSE,
        // ERROR_INVALID_HANDLE. No test checks NULL itself.
        return true;
    }
    let hl = hlocal_lock();
    if h & 7 == 4 && mem_from_handle_locked(&hl, ctx, h).is_none() {
        // Windows returns TRUE here (Wine's LocalUnlock gives FALSE: kernel32/tests/heap.c
        // 1586-1589 and 1620-1623 are todo_wine). We hold to Windows; programs GlobalUnlock
        // resource data, which was TRUE before moveable handles existed here.
        super::set_last_error(ERROR_INVALID_HANDLE);
        return true;
    }
    local_unlock_locked(&hl, ctx, h)
}

/// LocalReAlloc.
// Wine: dlls/kernelbase/memory.c LocalReAlloc
// provenance: wine-port dlls/kernelbase/memory.c [LocalReAlloc] (LGPL-2.1-or-later)
pub(crate) fn local_realloc(ctx: &mut Context, h: u32, size: u32, flags: u32) -> u32 {
    let mut hl = hlocal_lock();
    local_realloc_locked(&mut hl, ctx, h, size, flags)
}

fn local_realloc_locked(hl: &mut HLocal, ctx: &mut Context, h: u32, size: u32, flags: u32) -> u32 {
    let mut hf = heap_flags(flags);
    if let Some(p) = ptr_from_handle(h)
        && heap_block(ctx, p)
    {
        if flags & LMEM_MODIFY != 0 {
            return h;
        }
        if flags & LMEM_DISCARDABLE != 0 {
            super::set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        }
        if flags & LMEM_MOVEABLE == 0 {
            hf |= HEAP_FLAGS::REALLOC_IN_PLACE_ONLY;
        }
        let state = lock();
        let q = heap_realloc(&state.process_heap, &mut ctx.memory, hf, p, size);
        drop(state);
        if q == 0 {
            super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        }
        return q;
    }
    let Some(mem) = mem_from_handle_locked(hl, ctx, h) else {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    if flags & LMEM_MODIFY != 0 {
        if flags & LMEM_DISCARDABLE != 0 {
            let f = flags_of(ctx, mem) | MEM_FLAG_DISCARDABLE;
            set_flags(ctx, mem, f);
        }
        return h;
    }
    if flags & LMEM_DISCARDABLE != 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let old = ptr_of(ctx, mem);
    let locked = lock_of(ctx, mem) != 0;
    if size != 0 {
        if locked && flags & LMEM_MOVEABLE == 0 {
            hf |= HEAP_FLAGS::REALLOC_IN_PLACE_ONLY;
        }
        let state = lock();
        let p = if old == 0 {
            heap_alloc(&state.process_heap, &mut ctx.memory, hf, size)
        } else {
            heap_realloc(&state.process_heap, &mut ctx.memory, hf, old, size)
        };
        drop(state);
        if p == 0 {
            super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        }
        if old != 0 {
            drop_owner_locked(hl, old, h);
        }
        hl.owner.insert(p, h);
        let f = flags_of(ctx, mem) & !MEM_FLAG_DISCARDED;
        set_flags(ctx, mem, f);
        set_ptr(ctx, mem, p);
        return h;
    }
    if flags & LMEM_MOVEABLE != 0 && !locked {
        // Only a live block is freed (Wine's HeapFree validates): an entry whose block the
        // program already HeapFreed must not free it again (a double free corrupts the heap).
        if old != 0 && lock().process_heap.is_refused() {
            // (As in local_free: the block can't be given back, so the handle keeps it.)
            super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        }
        if old != 0 {
            drop_owner_locked(hl, old, h);
            let _ = lock().process_heap.free_live(&mut ctx.memory, old);
        }
        let f = flags_of(ctx, mem) | MEM_FLAG_DISCARDED;
        set_flags(ctx, mem, f);
        set_ptr(ctx, mem, 0);
        return h;
    }
    super::set_last_error(ERROR_INVALID_PARAMETER);
    0
}

/// GlobalReAlloc: a locked moveable block can't be discarded (size 0, or GMEM_DISCARDABLE
/// without GMEM_MODIFY: NULL); GMEM_MODIFY | GMEM_MOVEABLE turns a fixed block into a moveable
/// one (a new handle whose block it is); otherwise LocalReAlloc.
// Wine: dlls/kernel32/heap.c GlobalReAlloc
// provenance: wine-port dlls/kernel32/heap.c [GlobalReAlloc] (LGPL-2.1-or-later)
pub(crate) fn global_realloc(ctx: &mut Context, h: u32, size: u32, flags: u32) -> u32 {
    let mut hl = hlocal_lock();
    if flags & LMEM_MODIFY == 0
        && let Some(mem) = mem_from_handle_locked(&hl, ctx, h)
        && lock_of(ctx, mem) != 0
        && (size == 0 || flags & GMEM_DISCARDABLE != 0)
    {
        return 0;
    }
    let h = local_realloc_locked(&mut hl, ctx, h, size, flags);
    if h == 0 {
        return 0;
    }
    if flags & (LMEM_MOVEABLE | LMEM_MODIFY) == LMEM_MOVEABLE | LMEM_MODIFY
        && let Some(p) = ptr_from_handle(h)
    {
        return fixed_to_moveable_locked(&mut hl, ctx, p, flags);
    }
    h
}

/// GlobalReAlloc(GMEM_MODIFY | GMEM_MOVEABLE) of fixed block `p`: a new moveable handle whose
/// block is a copy of `p` (same size), and `p` freed. Windows moves the data: kernel32/tests/
/// heap.c 1743 and 1772 (todo_wine) check the entry's ptr is no longer `p`; Wine keeps `p` as
/// the moveable block. We hold to Windows. NULL with ERROR_NOT_ENOUGH_MEMORY (and `p` as it
/// was) when there's no room.
// Wine: dlls/kernel32/heap.c GlobalReAlloc (the handle set-up; the copy is Windows')
// provenance: wine-port dlls/kernel32/heap.c [GlobalReAlloc] (LGPL-2.1-or-later)
fn fixed_to_moveable_locked(hl: &mut HLocal, ctx: &mut Context, p: u32, flags: u32) -> u32 {
    let size = lock().process_heap.size(&mut ctx.memory, p);
    let nh = local_alloc_locked(hl, ctx, flags & !LMEM_ZEROINIT, 0);
    let Some(mem) = mem_from_handle_locked(hl, ctx, nh) else {
        return 0;
    };
    let state = lock();
    let q = heap_alloc(
        &state.process_heap,
        &mut ctx.memory,
        HEAP_FLAGS::empty(),
        size,
    );
    drop(state);
    if q == 0 {
        free_entry_locked(hl, ctx, mem);
        super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    }
    if !crate::guest::copy(&mut ctx.memory, q, p, size as usize) {
        // (Both are live heap blocks of `size` bytes, so this can't happen: if it does, the
        // conversion is undone and `p` stays as it was, as when there's no room.)
        log::error!("GlobalReAlloc(GMEM_MODIFY | GMEM_MOVEABLE): copy of {p:#x} to {q:#x} failed");
        lock().process_heap.free(&mut ctx.memory, q);
        free_entry_locked(hl, ctx, mem);
        super::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    }
    // H25: remove old owner BEFORE freeing `p`, and insert `q`'s owner under the same lock.
    hl.owner.remove(&p);
    lock().process_heap.free(&mut ctx.memory, p);
    hl.owner.insert(q, nh);
    let f = flags_of(ctx, mem) & !MEM_FLAG_DISCARDED;
    set_flags(ctx, mem, f);
    set_ptr(ctx, mem, q);
    nh
}

/// LocalSize/GlobalSize: a block's size (0 for a discarded one); 0 with ERROR_INVALID_HANDLE
/// for anything else.
// Wine: dlls/kernel32/heap.c LocalSize
// provenance: wine-port dlls/kernel32/heap.c [LocalSize] (LGPL-2.1-or-later)
pub(crate) fn local_size(ctx: &mut Context, h: u32) -> u32 {
    let hl = hlocal_lock();
    if let Some(p) = ptr_from_handle(h) {
        let state = lock();
        let heap = state.process_heap.lock();
        if heap.is_live(&ctx.memory, p) {
            return heap.size(&mut ctx.memory, p);
        }
    }
    if let Some(mem) = mem_from_handle_locked(&hl, ctx, h) {
        let p = ptr_of(ctx, mem);
        if p == 0 {
            return 0;
        }
        let state = lock();
        let heap = state.process_heap.lock();
        if !heap.is_live(&ctx.memory, p) {
            return 0;
        }
        return heap.size(&mut ctx.memory, p);
    }
    super::set_last_error(ERROR_INVALID_HANDLE);
    0
}

/// GlobalFlags: a moveable block's lock count with GMEM_DISCARDABLE, GMEM_DISCARDED and
/// GMEM_DDESHARE; 0 for a fixed block; GMEM_INVALID_HANDLE with ERROR_INVALID_HANDLE else.
// Wine: dlls/kernel32/heap.c GlobalFlags
// provenance: wine-port dlls/kernel32/heap.c [GlobalFlags] (LGPL-2.1-or-later)
pub(crate) fn global_flags(ctx: &mut Context, h: u32) -> u32 {
    if ptr_from_handle(h).is_some() {
        return 0;
    }
    let hl = hlocal_lock();
    let Some(mem) = mem_from_handle_locked(&hl, ctx, h) else {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return GMEM_INVALID_HANDLE;
    };
    let f = flags_of(ctx, mem);
    let mut out = u32::from(lock_of(ctx, mem));
    if f & MEM_FLAG_DISCARDABLE != 0 {
        out |= GMEM_DISCARDABLE;
    }
    if f & MEM_FLAG_DISCARDED != 0 {
        out |= GMEM_DISCARDED;
    }
    if f & MEM_FLAG_DDESHARE != 0 {
        out |= GMEM_DDESHARE;
    }
    out
}

/// LocalFlags: GlobalFlags, LMEM_DISCARDABLE for a discardable block.
// Wine: dlls/kernel32/heap.c LocalFlags
// provenance: wine-port dlls/kernel32/heap.c [LocalFlags] (LGPL-2.1-or-later)
pub(crate) fn local_flags(ctx: &mut Context, h: u32) -> u32 {
    let f = global_flags(ctx, h);
    if f & GMEM_DISCARDABLE != 0 {
        f | LMEM_DISCARDABLE
    } else {
        f
    }
}

/// LocalHandle/GlobalHandle: the handle of the block at `p` (a moveable block's handle, a
/// fixed block's own pointer); NULL with ERROR_INVALID_PARAMETER for NULL and
/// ERROR_INVALID_HANDLE for an address that isn't a block of the process heap.
// Wine: dlls/kernel32/heap.c LocalHandle
// provenance: wine-port dlls/kernel32/heap.c [LocalHandle] (LGPL-2.1-or-later)
pub(crate) fn local_handle(ctx: &mut Context, p: u32) -> u32 {
    if p == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let mut hl = hlocal_lock();
    if !heap_block(ctx, p) {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    // A moveable block's handle, while its entry still holds the block: an owner entry whose
    // handle was freed or now holds another block is stale (the block was HeapFreed behind
    // our back and handed out again), and goes.
    let h = hl.owner.get(&p).copied();
    match h {
        Some(h) if mem_from_handle_locked(&hl, ctx, h).is_some_and(|mem| ptr_of(ctx, mem) == p) => {
            h
        }
        Some(h) => {
            drop_owner_locked(&mut hl, p, h);
            p
        }
        None => p,
    }
}

/// `h` is a live moveable handle (ole32's HGLOBAL streams: a handle the caller freed under them
/// is no longer one, and Windows' GlobalLock of it is NULL).
pub(crate) fn is_moveable(h: u32) -> bool {
    hlocal_lock()
        .table
        .as_ref()
        .is_some_and(|t| t.live.contains(&h))
}
