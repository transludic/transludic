//! Heap review fixes of 2026-12-18 (traces/review-kernel32-2026-12-18.md): HeapValidate's
//! handle and pointer checks (issue 2261) and HEAP_ZERO_MEMORY's tail slack (2258).
// Expected values: Wine's dlls/kernel32/tests/heap.c (Windows' results): test_HeapCreate
// 278-301 and test_GlobalAlloc 1390-1434 (HeapValidate), test_heap_checks 3478-3494 (the slack).
use super::*;
use crate::heap::Heap;
use crate::test_util::{context_with, in_own_process};

const HEAP_ZERO_MEMORY: HEAP_FLAGS = HEAP_FLAGS::ZERO_MEMORY;

/// An address space with page 0 reserved (HeapCreate maps its heaps above it) and the process
/// heap in a region of its own, as tests_k32con's.
fn setup() -> runtime::Context {
    let ctx = context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x800_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    lock().process_heap = Heap::new(0x20_0000, 0x4_0000);
    ctx
}

/// heap.c 278-301: NULL validates the heap (TRUE, last error kept); an address inside a block
/// is FALSE; a 0-byte block is TRUE until freed, then FALSE; the last error is never set.
/// heap.c 1394-1434: a moveable GlobalAlloc handle's entry isn't a block of the process heap,
/// its data pointer is. A handle that is no heap is FALSE.
#[test]
fn heap_validate_checks_handle_and_pointer() {
    in_own_process(
        concat!(module_path!(), "::heap_validate_checks_handle_and_pointer"),
        || {
            let mut ctx = setup();
            let heap = HeapCreate(&mut ctx, 0, 0x1_0000, 0);
            assert_ne!(heap, 0);
            set_last_error(0xdead_beef);
            assert!(HeapValidate(&mut ctx, heap, 0, 0)); // 279-281
            assert_eq!(last_error(), 0xdead_beef);
            let buffer = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x100);
            assert_ne!(buffer, 0);
            assert!(HeapValidate(&mut ctx, heap, 0, buffer));
            assert!(!HeapValidate(&mut ctx, heap, 0, buffer + 0x40)); // 283-285
            assert_eq!(last_error(), 0xdead_beef);

            // The heap paths take the heap's own lock and not kernel32's state lock: the
            // handle was asked for above, so the heap's table has it (heap/owner.rs).
            let locks = state::LOCKS_TAKEN.get();
            let ptr = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0); // 287
            assert_eq!(state::LOCKS_TAKEN.get(), locks);
            assert_ne!(ptr, 0);
            assert!(HeapValidate(&mut ctx, heap, 0, ptr)); // 295-296
            let locks = state::LOCKS_TAKEN.get();
            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(ptr)));
            assert_eq!(state::LOCKS_TAKEN.get(), locks);
            assert!(!HeapValidate(&mut ctx, heap, 0, ptr)); // 299-301
            assert_eq!(last_error(), 0xdead_beef);
            // Another heap's block.
            let process = GetProcessHeap(&mut ctx);
            assert!(!HeapValidate(&mut ctx, process, 0, buffer));
            // A handle that is no heap.
            assert!(!HeapValidate(&mut ctx, 0x1234_5678, 0, buffer));

            let mem = GlobalAlloc(&mut ctx, GMEM::MOVEABLE, 0x10);
            assert_ne!(mem, 0);
            let data = GlobalLock(&mut ctx, mem);
            assert_ne!(data, 0);
            assert!(!HeapValidate(&mut ctx, process, 0, mem)); // 1430-1431 (the entry)
            assert!(HeapValidate(&mut ctx, process, 0, data)); // 1432-1433
        },
    );
}

/// heap.c 3478-3494: a HEAP_ZERO_MEMORY block of `size` bytes is zero up to the next multiple of
/// sizeof(void *), even where the same memory held 0xcc before.
#[test]
fn zero_memory_clears_the_tail_slack() {
    in_own_process(
        concat!(module_path!(), "::zero_memory_clears_the_tail_slack"),
        || {
            let mut ctx = setup();
            let heap = HeapCreate(&mut ctx, 0, 0x1_0000, 0);
            for size in [1u32, 2, 3, 5, 6, 7, 13] {
                let aligned = (size + 3) & !3;
                let p1 = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), size);
                assert!(crate::guest::fill(
                    &mut ctx.memory,
                    p1,
                    aligned as usize,
                    0xcc
                ));
                assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(p1)));
                let p2 = HeapAlloc(&mut ctx, heap, HEAP_ZERO_MEMORY, size);
                assert_eq!(p2, p1, "size {size}: the freed block is reused");
                let tail = crate::guest::bytes(&ctx.memory, p2, aligned as usize).unwrap();
                assert!(tail.iter().all(|&b| b == 0), "size {size}: {tail:x?}");
                assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(p2)));
            }
        },
    );
}

fn set_lfh(ctx: &mut runtime::Context, heap: u32) {
    ctx.memory.write::<u32>(0x200, 2); // HeapCompatibilityInformation: the LFH
    assert!(HeapSetInformation(ctx, heap, 0, 0x200, 4));
}

/// Wine: dlls/ntdll/heap.c heap_validate_ptr -> validate_used_block checks the one block: TRUE
/// for a live block of any kind (one of the heap's segments, a large block in its own arena, an
/// LFH block of a group: BLOCK_FLAG_LFH), FALSE once freed (BLOCK_FLAG_FREE / not
/// BLOCK_TYPE_USED) or for an address inside a block (heap.c 283-285: not a block header).
#[test]
fn heap_validate_lfh_big_large_and_grown_segment_blocks() {
    in_own_process(
        concat!(
            module_path!(),
            "::heap_validate_lfh_big_large_and_grown_segment_blocks"
        ),
        || {
            let mut ctx = setup();
            let heap = HeapCreate(&mut ctx, 0, 0, 0); // growable
            assert_ne!(heap, 0);
            set_lfh(&mut ctx, heap);
            let check = |ctx: &mut runtime::Context, p: u32, what: &str| {
                assert_ne!(p, 0, "{what}");
                assert!(HeapValidate(ctx, heap, 0, p), "{what}: live");
                assert!(!HeapValidate(ctx, heap, 0, p + 8), "{what}: inside");
                assert!(HeapFree(ctx, heap, 0, crate::Ptr::new(p)), "{what}");
                assert!(!HeapValidate(ctx, heap, 0, p), "{what}: freed");
            };
            // LFH blocks: the size in heavy use.
            let lfh: Vec<u32> = (0..0x20)
                .map(|_| HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 32))
                .collect();
            assert!(
                lock().heap(heap).unwrap().is_lfh(*lfh.last().unwrap()),
                "an LFH block"
            );
            check(&mut ctx, *lfh.last().unwrap(), "LFH");
            // A large block (LARGE_BLOCK, of the free list) and a big one (a range of its own).
            let large = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x8_0000);
            assert!(lock().heap(heap).unwrap().is_large(large));
            check(&mut ctx, large, "large");
            let big = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 32 << 20);
            assert!(lock().heap(heap).unwrap().big_blocks().0 > 0);
            check(&mut ctx, big, "big");
            // Blocks past the LFH's sizes until the heap has grown a second segment.
            let mut blocks = Vec::new();
            while lock().heap(heap).unwrap().segments().len() < 2 {
                blocks.push(HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x5000));
                assert!(blocks.len() < 0x1000, "the heap never grew");
            }
            assert!(blocks.len() >= 2, "{} blocks", blocks.len());
            let first = blocks[0];
            let last = *blocks.last().unwrap();
            assert!(HeapValidate(&mut ctx, heap, 0, first));
            check(&mut ctx, last, "second segment");
            // Blocks handed out after the first validation are found too (the index is kept),
            // a freed one's reuse included, and a moved HeapReAlloc's old block isn't.
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x5000);
            assert!(HeapValidate(&mut ctx, heap, 0, p));
            let q = HeapReAlloc(
                &mut ctx,
                heap,
                HEAP_FLAGS::empty(),
                crate::Ptr::new(p),
                0x40_0000,
            );
            assert_ne!(q, 0);
            assert_ne!(q, p, "moved");
            assert!(!HeapValidate(&mut ctx, heap, 0, p));
            assert!(HeapValidate(&mut ctx, heap, 0, q));
            check(&mut ctx, blocks[1], "freed, then");
            let again = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x5000);
            assert!(HeapValidate(&mut ctx, heap, 0, again));
            // A small block freed into a bin and handed out again from it.
            let small = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 100);
            assert!(HeapValidate(&mut ctx, heap, 0, small));
            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(small)));
            assert!(!HeapValidate(&mut ctx, heap, 0, small));
            let small2 = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 100);
            assert_eq!(small2, small, "from the bin");
            assert!(HeapValidate(&mut ctx, heap, 0, small2));
            // Two neighbours freed and coalesced, then one block over both: the second's old
            // address is inside it now.
            let a = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x5000);
            let b = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x5000);
            assert!(HeapValidate(&mut ctx, heap, 0, b));
            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(a)));
            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(b)));
            let c = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x9000);
            assert!(c < b && b < c + 0x9000, "{c:#x} over {a:#x} and {b:#x}");
            assert!(HeapValidate(&mut ctx, heap, 0, c));
            assert!(!HeapValidate(&mut ctx, heap, 0, b), "inside c");
        },
    );
}

#[cfg(feature = "interp")]
#[test]
fn heap_stdcall_from_interpreted_code() {
    in_own_process(
        concat!(module_path!(), "::heap_stdcall_from_interpreted_code"),
        || {
            let mut ctx = setup();
            const ALLOC: u32 = 0x500100;
            const FREE: u32 = 0x500110;
            const CODE: u32 = 0x500000;
            const DONE: u32 = runtime::RETURN_FROM_X86_ADDR32;
            ctx.blocks = runtime::CodeMap::made(&[
                (ALLOC, HeapAlloc_stdcall),
                (FREE, HeapFree_stdcall),
                (DONE, runtime::Context::return_from_x86),
            ]);
            runtime::interp_api::set_enabled(true);
            runtime::interp_api::add_code_range(CODE, CODE + 16, true);
            let ops = [
                // push 13; push HEAP_ZERO_MEMORY; push ecx; call esi; ret
                0x6a, 13, 0x6a, 8, 0x51, 0xff, 0xd6, 0xc3,
                // push eax; push 0; push ecx; call edi; ret
                0x50, 0x6a, 0, 0x51, 0xff, 0xd7, 0xc3,
            ];
            ctx.memory.bytes[CODE as usize..CODE as usize + ops.len()].copy_from_slice(&ops);
            let call = |ctx: &mut runtime::Context, handle, entry, arg| {
                let sp = ctx.cpu.regs.esp;
                ctx.cpu.regs.eax = arg;
                ctx.cpu.regs.ecx = handle;
                ctx.cpu.regs.esi = ALLOC;
                ctx.cpu.regs.edi = FREE;
                ctx.push32(DONE);
                assert_eq!(ctx.dispatch(entry), DONE);
                assert_eq!(ctx.cpu.regs.esp, sp);
                assert!(!ctx.unwinding);
                ctx.cpu.regs.eax
            };
            for heap in [
                GetProcessHeap(&mut ctx),
                HeapCreate(&mut ctx, 0, 0x10000, 0),
            ] {
                set_last_error(0x1234);
                let p = call(&mut ctx, heap, CODE, 0);
                assert_ne!(p, 0);
                assert!(HeapValidate(&mut ctx, heap, 0, p));
                assert_eq!(ctx.memory.read::<u32>(p + 12), 0);
                assert_eq!(call(&mut ctx, heap, CODE + 8, p), 1);
                assert_eq!(last_error(), 0x1234);
                assert!(!HeapValidate(&mut ctx, heap, 0, p));
                assert_eq!(call(&mut ctx, heap, CODE + 8, p), 0);
                assert_eq!(last_error(), 87);
            }
            assert_eq!(call(&mut ctx, 0, CODE, 0), 0);
            assert_eq!(last_error(), 6);
        },
    );
}

/// Removing the first grown segment shifts the later one's index.
/// Each HeapFree must validate afresh and release exactly its own segment.
#[test]
fn heap_free_tracks_grown_segments_after_removal() {
    in_own_process(
        concat!(
            module_path!(),
            "::heap_free_tracks_grown_segments_after_removal"
        ),
        || {
            let mut ctx = setup();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            let segments = || lock().heap(heap).unwrap().segments();
            let a = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x9_0000);
            let b = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x9_0000);
            let initial = segments();
            assert_eq!(initial.len(), 3);
            assert!(initial[1].0.contains(&a));
            assert!(initial[2].0.contains(&b));
            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(a)));
            assert!(!HeapValidate(&mut ctx, heap, 0, a));
            assert!(HeapValidate(&mut ctx, heap, 0, b));
            assert_eq!(segments(), [initial[0].clone(), initial[2].clone()]);
            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(b)));
            assert_eq!(segments(), [initial[0].clone()]);
        },
    );
}

/// HeapFree(heap, p) and HeapValidate(heap, 0, p), with the last error each leaves, from KEPT.
fn free(ctx: &mut runtime::Context, heap: HANDLE, p: u32) -> (bool, u32) {
    set_last_error(KEPT);
    (HeapFree(ctx, heap, 0, crate::Ptr::new(p)), last_error())
}

fn validate(ctx: &mut runtime::Context, heap: HANDLE, p: u32) -> (bool, u32) {
    set_last_error(KEPT);
    (HeapValidate(ctx, heap, 0, p), last_error())
}

const KEPT: u32 = 0xdead_beef;
/// ERROR_INVALID_PARAMETER.
const REFUSED: (bool, u32) = (false, 87);

/// Blocks of 0x5000 bytes, one at least, until `heap` has `count` segments: the last one.
fn grow(ctx: &mut runtime::Context, heap: HANDLE, count: usize) -> u32 {
    for _ in 0..0x1000 {
        let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 0x5000);
        assert_ne!(p, 0);
        if lock().heap(heap).unwrap().segments().len() >= count {
            return p;
        }
    }
    panic!("the heap has no {count} segments");
}

/// Pointers that are no block of the heap. Expected values: a probe under Wine 12.0-rc1 (32-bit,
/// HeapCreate(0, 0, 0), the last error 0xdeadbeef before each call), which agrees with
/// dlls/ntdll/heap.c: RtlFreeHeap is TRUE for NULL, else unsafe_block_from_ptr refuses the pointer
/// (its alignment first) with STATUS_INVALID_PARAMETER; RtlValidateHeap checks the whole heap for
/// NULL, else heap_validate_ptr finds no block, and it never sets the last error.
/// HeapFree of a grown segment's end isn't here: FALSE and 87 under Wine, TRUE from us.
#[test]
fn free_and_validate_of_pointers_that_are_no_block() {
    in_own_process(
        concat!(
            module_path!(),
            "::free_and_validate_of_pointers_that_are_no_block"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            assert_eq!(validate(ctx, heap, 0), (true, KEPT));
            assert_eq!(free(ctx, heap, 0), (true, KEPT));
            for p in 1..=3 {
                assert_eq!(validate(ctx, heap, p), (false, KEPT), "pointer {p}");
                assert_eq!(free(ctx, heap, p), REFUSED, "pointer {p}");
            }

            let segments = || lock().heap(heap).unwrap().segments();
            // A large block's segment is given back when the block is freed. (Wine's HeapFree of a
            // pointer into it is an access violation: nothing to compare.)
            let large = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 0x9_0000);
            assert!(segments().iter().skip(1).any(|(r, _)| r.contains(&large)));
            assert_eq!(validate(ctx, heap, large), (true, KEPT));
            assert_eq!(validate(ctx, heap, large + 0x4_0000), (false, KEPT));
            assert_eq!(free(ctx, heap, large), (true, KEPT));
            assert!(segments().iter().all(|(r, _)| !r.contains(&large)));
            for p in [large, large + 0x4_0000] {
                assert_eq!(validate(ctx, heap, p), (false, KEPT), "released, {p:#x}");
            }

            // The address right after a grown segment with free space at its end.
            let inside = grow(ctx, heap, 2);
            let (segment, space) = segments().last().unwrap().clone();
            assert!(segment.contains(&inside) && space != 0);
            assert_eq!(validate(ctx, heap, segment.end), (false, KEPT));
            assert_eq!(validate(ctx, heap, inside), (true, KEPT));
            assert_eq!(validate(ctx, heap, 0), (true, KEPT));
        },
    );
}
