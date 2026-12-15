//! HeapWalk, HeapQueryInformation and HeapSetInformation, and the LFH front end (heap/lfh.rs,
//! heap/walk.rs). A topic module of its own, so new tests don't append to the shared files.
// provenance: wine-data dlls/kernel32/tests/heap.c test_HeapCreate (test expectations, 519-601,
// 728-737, 857-996, 1207-1221)

use super::*;
use crate::Ptr;
use crate::test_util::in_own_process;

/// A page of scratch guest memory for the PROCESS_HEAP_ENTRY and the information buffers.
const ENTRY: u32 = 0x1_0100;
const INFO: u32 = 0x1_0200;
const SIZE: u32 = 0x1_0204;

const REGION: u16 = 0x1;
const UNCOMMITTED: u16 = 0x2;
const BUSY: u16 = 0x4;
const ERROR_NO_MORE_ITEMS: u32 = 259;

fn heap_context() -> runtime::Context {
    let ctx = crate::test_util::context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    let mut m = super::mappings();
    m.set_limit(0x800_0000);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    assert!(m.reserve_at("page".into(), 0x10000, 0x1000));
    ctx
}

/// (lpData, cbData, cbOverhead, iRegionIndex, wFlags, Region)
type Entry = (u32, u32, u8, u8, u16, [u32; 4]);

/// The test's `while ((ret = HeapWalk( heap, &entry ))) entries[count++] = entry;` from an
/// entry of 0xcd bytes with lpData NULL: the entries, and the last error once it stops.
fn walk(ctx: &mut runtime::Context, heap: u32) -> (Vec<Entry>, u32) {
    for i in 0..7 {
        ctx.memory.write::<u32>(ENTRY + 4 * i, 0xcdcd_cdcd);
    }
    ctx.memory.write::<u32>(ENTRY, 0);
    set_last_error(0xdeadbeef);
    let mut out = Vec::new();
    while HeapWalk(ctx, heap, ENTRY) {
        let w = |i: u32| ctx.memory.read::<u32>(ENTRY + 4 * i);
        let f = w(2);
        out.push((
            w(0),
            w(1),
            f as u8,
            (f >> 8) as u8,
            (f >> 16) as u16,
            [w(3), w(4), w(5), w(6)],
        ));
        assert!(out.len() < 256, "walk doesn't end");
    }
    (out, last_error())
}

fn query(ctx: &mut runtime::Context, heap: u32) -> u32 {
    ctx.memory.write::<u32>(INFO, 0xdead);
    assert!(HeapQueryInformation(ctx, heap, 0, INFO, 4, SIZE));
    assert_eq!(ctx.memory.read::<u32>(SIZE), 4);
    ctx.memory.read::<u32>(INFO)
}

fn set(ctx: &mut runtime::Context, heap: u32, value: u32) -> Result<(), u32> {
    ctx.memory.write::<u32>(INFO, value);
    set_last_error(0xdeadbeef);
    if HeapSetInformation(ctx, heap, 0, INFO, 4) {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// heap.c 519-601: a fresh HeapCreate(0, 0, 0) heap walks as its region, one free block and the
/// uncommitted rest, then ERROR_NO_MORE_ITEMS (Windows' values, the todo_wine ones included).
#[test]
fn heap_walk_of_a_new_heap() {
    in_own_process(concat!(module_path!(), "::heap_walk_of_a_new_heap"), || {
        let mut ctx = heap_context();
        let heap = HeapCreate(&mut ctx, 0, 0, 0);
        assert_ne!(heap, 0);
        let (e, error) = walk(&mut ctx, heap);
        assert_eq!(error, ERROR_NO_MORE_ITEMS);
        assert_eq!(e.len(), 3, "{e:x?}");
        let (r, free, unc) = (e[0], e[1], e[2]);
        assert_eq!(r.4, REGION);
        assert_eq!(r.0, heap);
        assert!(r.1 <= 0x1000);
        assert_eq!((r.2, r.3), (0, 0));
        assert_eq!(r.5[0], 0x400 * 4, "dwCommittedSize (heap.c 573)");
        assert_eq!(r.5[1], 0x10000 - r.5[0]);
        assert_eq!(r.5[3], unc.0 + unc.1, "lpLastBlock");
        assert_eq!(free.4, 0);
        assert_ne!(free.0, 0);
        assert_ne!(free.1, 0);
        assert_eq!((free.2, free.3), (16, 0));
        assert_eq!(unc.4, UNCOMMITTED);
        assert_eq!(unc.0, r.0 + r.5[0]);
        assert_eq!(unc.0, free.0 + free.1 + 2 * u32::from(free.2));
        assert!(unc.1 == r.5[1] - 0x1000 || unc.1 == r.5[1]);
    });
}

/// heap.c 602-737: two blocks of 5 * 0x20000 bytes (large blocks: the heap grows for them),
/// walked as busy entries; freed, the heap walks as 3 entries again (heap.c 737).
#[test]
fn heap_walk_after_large_blocks_are_freed() {
    in_own_process(
        concat!(module_path!(), "::heap_walk_after_large_blocks_are_freed"),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            let first = walk(&mut ctx, heap).0;
            let ptr = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::ZERO_MEMORY, 5 * 0x20000);
            let ptr1 = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::ZERO_MEMORY, 5 * 0x20000);
            assert!(ptr != 0 && ptr1 != 0);
            let (e, error) = walk(&mut ctx, heap);
            assert_eq!(error, ERROR_NO_MORE_ITEMS);
            for p in [ptr, ptr1] {
                let b = e.iter().find(|x| x.0 == p).expect("block listed");
                assert_eq!((b.1, b.3, b.4), (5 * 0x20000, 64, BUSY), "heap.c 720-723");
            }
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(ptr1)));
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(ptr)));
            let (e, error) = walk(&mut ctx, heap);
            assert_eq!(error, ERROR_NO_MORE_ITEMS);
            assert_eq!(e.len(), 3, "{e:x?}");
            assert_eq!(&e[..], &first[..], "heap.c 738: entries differ");
        },
    );
}

/// heap.c 857-906: HeapCompatibilityInformation is 0, set to 2 it stays 2 (0 and 1 then fail
/// with ERROR_GEN_FAILURE), and a HEAP_NO_SERIALIZE heap refuses it (ERROR_INVALID_PARAMETER).
#[test]
fn heap_compatibility_information() {
    in_own_process(
        concat!(module_path!(), "::heap_compatibility_information"),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_eq!(query(&mut ctx, heap), 0);
            assert_eq!(set(&mut ctx, heap, 2), Ok(()));
            assert_eq!(query(&mut ctx, heap), 2);
            assert_eq!(set(&mut ctx, heap, 0), Err(31));
            assert_eq!(set(&mut ctx, heap, 1), Err(31));
            assert_eq!(query(&mut ctx, heap), 2);
            assert!(HeapDestroy(&mut ctx, heap));

            let heap = HeapCreate(&mut ctx, 1, 0, 0); // HEAP_NO_SERIALIZE
            assert_eq!(query(&mut ctx, heap), 0);
            assert_eq!(set(&mut ctx, heap, 2), Err(87));
            assert_eq!(query(&mut ctx, heap), 0);
            assert!(HeapDestroy(&mut ctx, heap));
        },
    );
}

/// heap.c 911-923 and 1207-1221: 0x12 allocations of 0 bytes turn the LFH on by themselves
/// (HeapCompatibilityInformation 0, then 2).
#[test]
fn lfh_turns_on_by_allocation_pattern() {
    in_own_process(
        concat!(module_path!(), "::lfh_turns_on_by_allocation_pattern"),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_eq!(query(&mut ctx, heap), 0);
            let ptrs: Vec<u32> = (0..0x12)
                .map(|_| HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0))
                .collect();
            for &p in &ptrs {
                assert_ne!(p, 0);
                assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), 0);
                assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
            }
            assert_eq!(query(&mut ctx, heap), 2);
        },
    );
}

/// heap.c 939-996: with HeapCompatibilityInformation set to 2 the LFH still waits for the
/// pattern: 0x11 blocks of 24 + 2 * sizeof(void *) bytes freed again leave the heap walking as
/// 3 entries (957); 0x12 more come from an LFH group, whose blocks, freed, walk one by one
/// (more than 24 entries, 978; Windows' values, todo_wine) as free entries of 0x20 bytes with
/// 2 * sizeof(void *) overhead (992-996), the free space before them a free entry (986).
#[test]
fn lfh_blocks_walk_one_by_one() {
    in_own_process(
        concat!(module_path!(), "::lfh_blocks_walk_one_by_one"),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_eq!(set(&mut ctx, heap, 2), Ok(()));
            let size = 24 + 2 * 4;
            let ptrs: Vec<u32> = (0..0x11)
                .map(|_| HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), size))
                .collect();
            for &p in &ptrs {
                assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
            }
            let (e, error) = walk(&mut ctx, heap);
            assert_eq!(error, ERROR_NO_MORE_ITEMS);
            assert_eq!(e.len(), 3, "heap.c 957: {e:x?}");
            assert_eq!(
                (e[0].0, e[0].4, e[1].4, e[2].4),
                (heap, REGION, 0, UNCOMMITTED)
            );

            let ptrs: Vec<u32> = (0..0x12)
                .map(|_| HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), size))
                .collect();
            for &p in &ptrs {
                assert_ne!(p, 0);
                assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), size);
            }
            let (e, _) = walk(&mut ctx, heap);
            for &p in &ptrs {
                let b = e.iter().find(|x| x.0 == p).expect("LFH block listed");
                assert_eq!((b.1, b.4), (size, BUSY));
            }
            for &p in &ptrs {
                assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
                assert!(!HeapFree(&mut ctx, heap, 0, Ptr::new(p)), "freed twice");
            }
            let (e, error) = walk(&mut ctx, heap);
            assert_eq!(error, ERROR_NO_MORE_ITEMS);
            assert!(e.len() > 24, "heap.c 978: got count {}", e.len());
            assert_eq!((e[0].0, e[0].4, e[1].4), (heap, REGION, 0));
            let lfh: Vec<_> = e.iter().filter(|x| x.4 == 0 && x.1 == 0x20).collect();
            assert!(lfh.len() >= 0x12, "{e:x?}");
            assert!(lfh.iter().all(|x| x.2 == 8));
            assert_eq!(e[e.len() - 1].4, UNCOMMITTED);
        },
    );
}

/// An LFH block reallocated as HeapReAlloc documents it: shrunk in place (HeapSize the new
/// size), grown past its slot moved with its contents.
#[test]
fn lfh_block_realloc() {
    in_own_process(concat!(module_path!(), "::lfh_block_realloc"), || {
        let mut ctx = heap_context();
        let heap = HeapCreate(&mut ctx, 0, 0, 0);
        let ptrs: Vec<u32> = (0..0x12)
            .map(|_| HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0))
            .collect();
        let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 12);
        ctx.memory.write::<u32>(p, 0x1234_5678);
        let q = HeapReAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), 4);
        assert_eq!(q, p);
        assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(q)), 4);
        let r = HeapReAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), Ptr::new(q), 0x100);
        assert_ne!(r, 0);
        assert_eq!(ctx.memory.read::<u32>(r), 0x1234_5678);
        assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(r)), 0x100);
        for p in ptrs {
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
        }
        assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(r)));
    });
}

/// HEAP_REALLOC_IN_PLACE_ONLY doesn't grow a small block into a large one (Wine's block size
/// of at least HEAP_MIN_LARGE_BLOCK_SIZE, 0xffff * 8 - 0x1000), room after it or not: NULL,
/// ERROR_NOT_ENOUGH_MEMORY, the block as it was. 0x7eff0 bytes is a large block for Wine
/// (0x7eff8 with its header) though not for this heap's own rule.
// Wine: dlls/ntdll/heap.c heap_resize_block 2206 ("growing small block to large block")
#[test]
fn in_place_growth_to_a_large_block_is_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::in_place_growth_to_a_large_block_is_refused"
        ),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0x10_0000, 0);
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x1000);
            assert_ne!(p, 0);
            set_last_error(0xdeadbeef);
            let q = HeapReAlloc(
                &mut ctx,
                heap,
                HEAP_FLAGS::REALLOC_IN_PLACE_ONLY,
                Ptr::new(p),
                0x7eff0,
            );
            assert_eq!(q, 0);
            assert_eq!(last_error(), 8); // ERROR_NOT_ENOUGH_MEMORY
            assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), 0x1000);
            // Below the large-block size it grows where it is.
            let q = HeapReAlloc(
                &mut ctx,
                heap,
                HEAP_FLAGS::REALLOC_IN_PLACE_ONLY,
                Ptr::new(p),
                0x7efe0,
            );
            assert_eq!(q, p);
        },
    );
}
