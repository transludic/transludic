//! Free ranges through the API: the ranges of a full heap join into one again whatever order
//! its blocks are freed in; a block among hundreds of ranges grows in place into the range after
//! it and not into a live block; a large block is no block of the heap once HeapFree freed it
//! or a HeapReAlloc moved it; a small block freed last, alone in a grown segment, is neither
//! lost nor listed.
// Expected values: deusex-web tools/wineprobe/kernel32_heap_ranges.c run under Wine 12.0-rc1
// (kernel32_heap_ranges.wine.txt). They agree with Wine: dlls/ntdll/heap.c (free_used_block and
// create_free_block join a freed block with the free blocks before and after it;
// heap_resize_in_place takes the next block when it is free and large enough, else
// STATUS_NO_MEMORY) and with Microsoft's pages for HeapCreate (with a maximum size the heap
// can't grow), HeapReAlloc (HEAP_ZERO_MEMORY zeroes the added bytes;
// HEAP_REALLOC_IN_PLACE_ONLY never moves the block), HeapWalk and HeapSize (the size asked).
use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};

const MEMORY: usize = 0x1000_0000;
/// Scratch guest memory for HeapWalk's PROCESS_HEAP_ENTRY.
const ENTRY: u32 = 0x1_0100;
const NO_SERIALIZE: u32 = 0x1;
const BUSY: u32 = 0x4;
const KEPT: u32 = 0xdead_beef;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_NO_MORE_ITEMS: u32 = 259;
const IN_PLACE_ZERO: HEAP_FLAGS = HEAP_FLAGS::REALLOC_IN_PLACE_ONLY.union(HEAP_FLAGS::ZERO_MEMORY);

fn setup() -> runtime::Context {
    let ctx = context_with(MEMORY);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(MEMORY);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("page".into(), 0x10000, 0x1000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    ctx
}

fn alloc(ctx: &mut runtime::Context, heap: HANDLE, size: u32) -> u32 {
    HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), size)
}

fn free(ctx: &mut runtime::Context, heap: HANDLE, p: u32) -> bool {
    HeapFree(ctx, heap, 0, Ptr::new(p))
}

fn fill(ctx: &mut runtime::Context, p: u32, size: u32, byte: u8) {
    for i in 0..size {
        ctx.memory.write::<u8>(p.wrapping_add(i), byte);
    }
}

fn filled(ctx: &mut runtime::Context, p: u32, size: u32, byte: u8) -> bool {
    (0..size).all(|i| ctx.memory.read::<u8>(p.wrapping_add(i)) == byte)
}

/// HeapValidate's answer and the last error after it (KEPT before).
fn validate(ctx: &mut runtime::Context, heap: HANDLE, p: u32) -> (bool, u32) {
    set_last_error(KEPT);
    (HeapValidate(ctx, heap, 0, p), last_error())
}

fn in_heap<R>(heap: HANDLE, f: impl FnOnce(&crate::heap::Heap) -> R) -> R {
    match lock().heap(heap) {
        Some(h) => f(h),
        None => panic!("no heap {heap:#x}"),
    }
}

/// The same sequence every run (xorshift).
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// A heap of a fixed size is filled with blocks too large for an exact-size bin, and every other
/// one is freed: well over a hundred ranges, none of which holds a larger block. Once the rest
/// are freed, in a shuffled order, blocks of most of the heap's size fit: the ranges joined.
/// (The probe's "fixed:" lines.)
#[test]
fn the_ranges_of_a_full_heap_join_into_one() {
    in_own_process(
        concat!(module_path!(), "::the_ranges_of_a_full_heap_join_into_one"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, NO_SERIALIZE, 0x1_0000, 0x48_0000);
            assert_ne!(heap, 0);
            let mut blocks = Vec::new();
            loop {
                let p = alloc(ctx, heap, 0x4100);
                if p == 0 {
                    break;
                }
                blocks.push(p);
                assert!(blocks.len() < 2048, "a heap of a fixed size fills up");
            }
            assert!(blocks.len() >= 256, "{} blocks", blocks.len());
            // (Not the last block: the space after it would join its range.)
            let Some(last) = blocks.pop() else {
                panic!("a block at least");
            };
            let mut rest = Vec::new();
            for (i, &p) in blocks.iter().enumerate() {
                if i & 1 == 1 {
                    assert!(free(ctx, heap, p));
                } else {
                    rest.push(p);
                }
            }
            rest.push(last);
            assert!(in_heap(heap, |h| h.free_range_count()) >= 128);
            set_last_error(KEPT);
            assert_eq!(alloc(ctx, heap, 0x4200), 0, "no range holds 0x4200 bytes");
            assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY);

            // The probe's shuffle: the same seed and algorithm.
            let mut rng = Rng(0x2969);
            for i in (1..rest.len()).rev() {
                let j = (rng.next() as usize)
                    .checked_rem(i.saturating_add(1))
                    .unwrap_or(0);
                rest.swap(i, j);
            }
            for p in rest {
                assert!(free(ctx, heap, p), "HeapFree({p:#x})");
            }
            for size in [0x4_0000, 0x5_0000, 0x7_0000] {
                let p = alloc(ctx, heap, size);
                assert_ne!(p, 0, "{size:#x} bytes fit once every block is free");
                assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), size);
                assert!(free(ctx, heap, p));
            }
        },
    );
}

/// Among some 300 free ranges, HEAP_REALLOC_IN_PLACE_ONLY growth takes the free range after the
/// block (the same pointer, the last error untouched, the old bytes kept and the added ones
/// zero with HEAP_ZERO_MEMORY, though the freed block there held other bytes); with a live
/// block after it, it is NULL and ERROR_NOT_ENOUGH_MEMORY, and both blocks are as they were.
/// (The probe's "in place" lines.)
#[test]
fn in_place_growth_among_hundreds_of_free_ranges() {
    in_own_process(
        concat!(
            module_path!(),
            "::in_place_growth_among_hundreds_of_free_ranges"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, NO_SERIALIZE, 0, 0);
            assert_ne!(heap, 0);
            let byte = |i: usize| 0x40 | (i & 0x3f) as u8;
            let mut blocks = Vec::new();
            for i in 0..640 {
                let p = alloc(ctx, heap, 0x500);
                assert_ne!(p, 0);
                fill(ctx, p, 0x500, byte(i));
                blocks.push(p);
            }
            // Every other block of the first 600; the last 40 stay.
            for (i, &p) in blocks.iter().enumerate().take(600) {
                if i & 1 == 1 {
                    assert!(free(ctx, heap, p));
                }
            }
            assert!(in_heap(heap, |h| h.free_range_count()) >= 200);
            let block = |i: usize| match blocks.get(i) {
                Some(&p) => p,
                None => panic!("no block {i}"),
            };

            // Block 101, the one after it, is free.
            let p = block(100);
            set_last_error(KEPT);
            let r = HeapReAlloc(ctx, heap, IN_PLACE_ZERO, Ptr::new(p), 0x700);
            assert_eq!((r, last_error()), (p, KEPT));
            assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), 0x700);
            assert!(filled(ctx, p, 0x500, byte(100)), "the old bytes");
            assert!(
                filled(ctx, p.wrapping_add(0x500), 0x200, 0),
                "the added ones"
            );

            // Block 621 is live.
            let q = block(620);
            set_last_error(KEPT);
            let r = HeapReAlloc(ctx, heap, IN_PLACE_ZERO, Ptr::new(q), 0x700);
            assert_eq!((r, last_error()), (0, ERROR_NOT_ENOUGH_MEMORY));
            assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(q)), 0x500);
            assert!(filled(ctx, q, 0x500, byte(620)));
            assert!(filled(ctx, block(621), 0x500, byte(621)));
        },
    );
}

/// A block of 0x90000 bytes is a region of its own on Windows. Once HeapFree freed it, or a
/// HeapReAlloc that can't grow it moved it (its bytes kept), the old pointer is no block:
/// HeapValidate is FALSE and leaves the last error alone. The segment it had here is given back
/// either way. (The probe's "large:" lines. Their MEM_FREE from VirtualQuery isn't checked:
/// VirtualQuery reports memory it doesn't track as committed, deusex-web issue 2993.)
#[test]
fn a_large_block_freed_or_moved_is_no_block() {
    in_own_process(
        concat!(module_path!(), "::a_large_block_freed_or_moved_is_no_block"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            let in_a_segment =
                |p: u32| in_heap(heap, |h| h.segments().iter().any(|(r, _)| r.contains(&p)));
            let p = alloc(ctx, heap, 0x9_0000);
            assert_ne!(p, 0);
            assert_eq!(validate(ctx, heap, p), (true, KEPT));
            assert!(free(ctx, heap, p));
            assert_eq!(validate(ctx, heap, p), (false, KEPT));
            assert!(!in_a_segment(p), "given back");

            let p = alloc(ctx, heap, 0x9_0000);
            assert_ne!(p, 0);
            fill(ctx, p, 0x9_0000, 0x5a);
            let r = HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), 0x20_0000);
            assert_ne!(r, 0);
            assert_ne!(r, p, "moved");
            assert!(filled(ctx, r, 0x9_0000, 0x5a));
            assert_eq!(validate(ctx, heap, p), (false, KEPT));
            assert_eq!(validate(ctx, heap, r), (true, KEPT));
            assert!(!in_a_segment(p), "given back");
        },
    );
}

/// The last block freed in a heap that grew is a small one (of an exact-size bin once freed),
/// alone in a grown segment. Live, HeapValidate knows it; freed, it doesn't, the walk lists no
/// busy block and ends with ERROR_NO_MORE_ITEMS, and a block of its size is allocated again.
/// (The probe's "small:" lines. The calls before the checked ones differ from the probe's 64
/// blocks of 0x5000 bytes and one of 16: the small block must be alone in a grown segment of
/// this heap, and only this heap can say where its second segment starts, so the test allocates
/// until it is there. The probe's values don't depend on where the block is: with
/// HEAP_NO_SERIALIZE Wine's heap has no low-fragmentation buckets either, and HeapValidate,
/// HeapWalk and HeapSize of one freed or live block answer the same in any segment.)
#[test]
fn a_small_block_freed_last_in_a_grown_segment() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_small_block_freed_last_in_a_grown_segment"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, NO_SERIALIZE, 0, 0);
            assert_ne!(heap, 0);
            let segments = || in_heap(heap, |h| h.segments());
            // Blocks of 0x5000 bytes until the heap has a second segment: the last one is in it.
            let mut others = Vec::new();
            while segments().len() < 2 {
                let p = alloc(ctx, heap, 0x5000);
                assert_ne!(p, 0);
                others.push(p);
            }
            let Some((second, _)) = segments().get(1).cloned() else {
                panic!("the second segment");
            };
            // 16-byte blocks use up what the first segment has left, until one is in the second.
            let mut small = 0;
            while !second.contains(&small) {
                others.push(small);
                small = alloc(ctx, heap, 16);
                assert_ne!(small, 0);
                assert!(others.len() < 0x1_0000, "a block in the second segment");
            }
            assert!(!in_heap(heap, |h| h.is_lfh(small)));
            // (HeapFree of NULL, the first `small`, is TRUE.)
            for p in others {
                assert!(free(ctx, heap, p));
            }
            assert_eq!(segments().len(), 2);
            assert_eq!(validate(ctx, heap, small), (true, KEPT));
            assert!(free(ctx, heap, small));
            assert_eq!(validate(ctx, heap, small), (false, KEPT));

            for i in 0..7 {
                ctx.memory.write::<u32>(ENTRY.wrapping_add(4 * i), 0);
            }
            set_last_error(KEPT);
            let mut entries = 0;
            while HeapWalk(ctx, heap, ENTRY) {
                let data = ctx.memory.read::<u32>(ENTRY);
                let flags = ctx.memory.read::<u32>(ENTRY.wrapping_add(8)) >> 16;
                assert_eq!(flags & BUSY, 0, "a busy block at {data:#x}");
                entries += 1;
                assert!(entries < 1_000_000, "the walk doesn't end");
            }
            assert_eq!(last_error(), ERROR_NO_MORE_ITEMS);

            let p = alloc(ctx, heap, 16);
            assert_ne!(p, 0);
            assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), 16);
        },
    );
}
