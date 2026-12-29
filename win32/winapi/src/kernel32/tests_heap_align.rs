// SPDX-License-Identifier: Apache-2.0
//! Block alignment in both widths (issue 3709). HeapAlloc's blocks, and with them LocalAlloc's,
//! GlobalAlloc's and HeapReAlloc's, are at multiples of MEMORY_ALLOCATION_ALIGNMENT: 8 in a 32-bit
//! program, 16 in a 64-bit one (Microsoft's HeapAlloc,
//! learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapalloc). Large blocks are at
//! multiples of 8 pointers, some of them not of 16 pointers (Wine kernel32 tests heap.c 356-357).
// provenance: clean (Microsoft's documentation; dlls/kernel32/tests/heap.c 334-364, 977-996)

use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;
use std::collections::BTreeMap;

/// HeapSetInformation's value: inside the "page" mapping.
const INFO: u32 = 0x1_0100;

fn program(long_mode: bool) -> Context {
    let mut ctx = context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x800_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("page".into(), 0x10000, 0x1000));
    }
    // (As process.rs makes it, with a small first segment so that it grows here.)
    let heap = crate::heap::Heap::create("process heap", 0x10000, 0x10000).for_program(long_mode);
    lock().process_heap = heap;
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    ctx
}

fn aligned(p: u32, align: u32, what: &str) -> u32 {
    assert_ne!(p, 0, "{what}");
    assert_eq!(p % align, 0, "{what}: {p:#x}");
    p
}

/// A heap's live blocks with their sizes, each filled with a byte of its own: a header or a
/// rounding that is wrong shows as a neighbour's bytes changed.
#[derive(Default)]
struct Live {
    blocks: Vec<(u32, u32, u8)>,
    next: u8,
}

impl Live {
    fn add(&mut self, ctx: &mut Context, p: u32, size: u32) {
        self.next = self.next.wrapping_add(1);
        ctx.memory[p..][..size as usize].fill(self.next);
        self.blocks.push((p, size, self.next));
    }

    fn check(&self, ctx: &mut Context, heap: u32) {
        for &(p, size, byte) in &self.blocks {
            assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), size, "{p:#x}");
            assert!(HeapValidate(ctx, heap, 0, p), "{p:#x}");
            let kept = ctx.memory[p..][..size as usize].iter().all(|&b| b == byte);
            assert!(kept, "{p:#x}+{size:#x} changed");
        }
    }

    fn free(&mut self, ctx: &mut Context, heap: u32, at: usize) -> u32 {
        let (p, size, _) = self.blocks.remove(at);
        assert!(HeapFree(ctx, heap, 0, Ptr::new(p)), "{p:#x}");
        size
    }

    fn free_all(&mut self, ctx: &mut Context, heap: u32) {
        while !self.blocks.is_empty() {
            self.free(ctx, heap, 0);
        }
    }
}

fn alloc(ctx: &mut Context, heap: u32, size: u32, align: u32, live: &mut Live) -> u32 {
    let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), size);
    aligned(p, align, &format!("HeapAlloc {size:#x}"));
    live.add(ctx, p, size);
    p
}

/// HeapAlloc, HeapReAlloc (grow, shrink, in place), free and reuse, and HEAP_ADD_USER_INFO.
fn small_blocks(ctx: &mut Context, heap: u32, align: u32) {
    let sizes: Vec<u32> = (0..=48)
        .chain([100, 255, 257, 1000, 4096, 4100, 16380, 16385, 20000, 40000])
        .collect();
    let mut live = Live::default();
    for &size in &sizes {
        alloc(ctx, heap, size, align, &mut live);
    }
    live.check(ctx, heap);

    for block in &mut live.blocks {
        let (_, first, byte) = *block;
        for (size, flags) in [
            (first + 9, HEAP_FLAGS::empty()),
            (first / 2, HEAP_FLAGS::empty()),
            (first / 2 + 3, HEAP_FLAGS::ZERO_MEMORY),
        ] {
            let (p, old, _) = *block;
            let q = HeapReAlloc(ctx, heap, flags, Ptr::new(p), size);
            aligned(q, align, &format!("HeapReAlloc {old:#x} to {size:#x}"));
            let kept = old.min(size) as usize;
            assert!(ctx.memory[q..][..kept].iter().all(|&b| b == byte));
            ctx.memory[q..][..size as usize].fill(byte);
            *block = (q, size, byte);
        }
    }
    live.check(ctx, heap);

    // Every other block freed and its size allocated again: from the bins and the holes.
    let mut freed = Vec::new();
    for i in (0..live.blocks.len()).rev().step_by(2) {
        freed.push(live.free(ctx, heap, i));
    }
    for &size in &freed {
        alloc(ctx, heap, size, align, &mut live);
    }
    live.check(ctx, heap);
    // All freed: the free ranges join, and the blocks are cut from them anew.
    live.free_all(ctx, heap);
    for &size in sizes.iter().rev() {
        alloc(ctx, heap, size, align, &mut live);
    }
    for size in [0, 1, 12, 13, 100, 4000] {
        let p = HeapAlloc(ctx, heap, HEAP_FLAGS::ADD_USER_INFO, size);
        aligned(p, align, &format!("HEAP_ADD_USER_INFO {size:#x}"));
        live.add(ctx, p, size);
        let q = HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), size + 40);
        aligned(q, align, "HeapReAlloc of a HEAP_ADD_USER_INFO block");
        let last = live.blocks.len() - 1;
        let byte = live.blocks[last].2;
        ctx.memory[q..][..(size + 40) as usize].fill(byte);
        live.blocks[last] = (q, size + 40, byte);
    }
    live.check(ctx, heap);
    live.free_all(ctx, heap);
}

/// Enough blocks that the heap maps another segment.
fn later_segments(ctx: &mut Context, heap: u32, align: u32) {
    let before = lock().heap(heap).map_or(0, |h| h.segments().len());
    let mut live = Live::default();
    for i in 0..300 {
        alloc(ctx, heap, 0x1000 + i % 17, align, &mut live);
    }
    let after = lock().heap(heap).map_or(0, |h| h.segments().len());
    assert!(after > before, "{before} segments, then {after}");
    live.check(ctx, heap);
    live.free_all(ctx, heap);
}

/// Blocks of 1 MB (heap.c 349-357) and, on a growable heap, of 33 MB (a range of its own).
fn large_blocks(ctx: &mut Context, heap: u32, large: u32) {
    let mut ones = 0;
    let mut blocks = Vec::new();
    for _ in 0..4 {
        let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 0x10_0000);
        ones |= aligned(p, large, "a large block");
        blocks.push(p);
    }
    assert_ne!(ones & large, 0, "heap.c 357");
    for p in blocks {
        let q = HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), 0x12_0000);
        aligned(q, large, "a large block moved");
        let r = HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(q), 0x11_0000);
        aligned(r, large, "a large block shrunk");
        assert!(HeapFree(ctx, heap, 0, Ptr::new(r)));
    }
    for _ in 0..2 {
        let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 0x210_0000);
        aligned(p, large, "a block of 33 MB");
        assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), 0x210_0000);
        assert!(HeapValidate(ctx, heap, 0, p));
        assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
    }
}

/// A HeapCreate heap whose low-fragmentation front end serves the small sizes.
fn lfh_blocks(ctx: &mut Context, heap: u32, align: u32) {
    let mut live = Live::default();
    for round in 0..2 {
        for size in [1, 8, 13, 24, 40, 200] {
            let mut last = 0;
            for _ in 0..50 {
                last = alloc(ctx, heap, size, align, &mut live);
            }
            assert!(
                lock().heap(heap).is_some_and(|h| h.in_lfh_group(last)),
                "round {round}: {size:#x} not from a group"
            );
        }
        live.check(ctx, heap);
        let (p, size, _) = live.blocks[live.blocks.len() - 1];
        live.free(ctx, heap, live.blocks.len() - 1);
        assert_eq!(alloc(ctx, heap, size, align, &mut live), p);
        let q = HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), size + 100);
        aligned(q, align, "HeapReAlloc out of a group");
        ctx.memory[q..][..(size + 100) as usize].fill(0x5a);
        let last = live.blocks.len() - 1;
        live.blocks[last] = (q, size + 100, 0x5a);
        live.check(ctx, heap);
        live.free_all(ctx, heap);
    }
}

/// HeapWalk lists every block where it is with its size (heap.c 977-996), and HeapSummary's
/// count agrees.
fn walk(ctx: &mut Context, heap: u32, align: u32) {
    let mut live = Live::default();
    for i in 0..200u32 {
        alloc(ctx, heap, i % 61, align, &mut live);
    }
    for i in (0..live.blocks.len()).rev().step_by(3) {
        live.free(ctx, heap, i);
    }
    let want: BTreeMap<u32, u32> = live.blocks.iter().map(|&(p, s, _)| (p, s)).collect();
    {
        let state = lock();
        let h = state.heap(heap).expect("the heap");
        let mut busy = BTreeMap::new();
        let mut entry = h.walk(&ctx.memory, 0, 0);
        for _ in 0..10_000 {
            let Ok(e) = entry else {
                break;
            };
            // PROCESS_HEAP_ENTRY_BUSY
            if e.flags & 4 != 0 {
                busy.insert(e.data, e.size);
            }
            entry = h.walk(&ctx.memory, e.data, e.flags);
        }
        assert_eq!(entry.err(), Some(259), "ERROR_NO_MORE_ITEMS");
        assert_eq!(busy, want);
        let (allocated, _) = h.summary(&mut ctx.memory);
        assert_eq!(allocated, want.values().map(|&s| u64::from(s)).sum::<u64>());
    }
    live.free_all(ctx, heap);
}

/// LocalAlloc, GlobalAlloc and their ReAllocs, fixed and moveable.
fn local_and_global(ctx: &mut Context, align: u32) {
    const LMEM_MOVEABLE: u32 = 2;
    const LMEM_ZEROINIT: u32 = 0x40;
    for size in [1, 7, 8, 24, 100, 5000, 40000] {
        for flags in [0, LMEM_ZEROINIT] {
            let p = LocalAlloc(ctx, flags, size);
            aligned(p, align, "LocalAlloc");
            let q = LocalReAlloc(ctx, p, size + 50, LMEM_MOVEABLE);
            aligned(q, align, "LocalReAlloc of a fixed block");
            assert_eq!(LocalFree(ctx, q), 0);
        }
        let h = LocalAlloc(ctx, LMEM_MOVEABLE, size);
        assert_ne!(h, 0);
        aligned(LocalLock(ctx, h), align, "LocalLock");
        LocalUnlock(ctx, h);
        assert_eq!(LocalReAlloc(ctx, h, size + 500, LMEM_MOVEABLE), h);
        aligned(LocalLock(ctx, h), align, "LocalLock after LocalReAlloc");
        LocalUnlock(ctx, h);
        assert_eq!(LocalFree(ctx, h), 0);

        let p = GlobalAlloc(ctx, GMEM::empty(), size);
        aligned(p, align, "GlobalAlloc");
        let q = GlobalReAlloc(ctx, p, size + 50, GMEM::MOVEABLE);
        aligned(q, align, "GlobalReAlloc of a fixed block");
        assert_eq!(GlobalFree(ctx, Ptr::new(q)), 0);
        let h = GlobalAlloc(ctx, GMEM::MOVEABLE, size);
        assert_ne!(h, 0);
        aligned(GlobalLock(ctx, h), align, "GlobalLock");
        GlobalUnlock(ctx, h);
        assert_eq!(GlobalReAlloc(ctx, h, size + 500, GMEM::MOVEABLE), h);
        aligned(GlobalLock(ctx, h), align, "GlobalLock after GlobalReAlloc");
        GlobalUnlock(ctx, h);
        assert_eq!(GlobalFree(ctx, Ptr::new(h)), 0);
    }
}

fn every_block(long_mode: bool) {
    let mut ctx = program(long_mode);
    let ctx = &mut ctx;
    let (align, large) = if long_mode { (16, 64) } else { (8, 32) };

    let process = GetProcessHeap(ctx);
    small_blocks(ctx, process, align);
    later_segments(ctx, process, align);
    large_blocks(ctx, process, large);
    local_and_global(ctx, align);

    let growable = HeapCreate(ctx, 0, 0, 0);
    assert_ne!(growable, 0);
    small_blocks(ctx, growable, align);
    later_segments(ctx, growable, align);
    large_blocks(ctx, growable, large);
    walk(ctx, growable, align);

    let fixed = HeapCreate(ctx, 0, 0x20_0000, 0x20_0000);
    assert_ne!(fixed, 0);
    small_blocks(ctx, fixed, align);
    walk(ctx, fixed, align);

    let lfh = HeapCreate(ctx, 0, 0, 0);
    ctx.memory.write::<u32>(INFO, 2);
    assert!(HeapSetInformation(ctx, lfh, 0, INFO, 4));
    lfh_blocks(ctx, lfh, align);
    walk(ctx, lfh, align);
}

#[test]
fn a_32_bit_program() {
    in_own_process(concat!(module_path!(), "::a_32_bit_program"), || {
        every_block(false);
    });
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program() {
    in_own_process(concat!(module_path!(), "::a_64_bit_program"), || {
        every_block(true);
    });
}
