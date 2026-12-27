//! HeapCreate's reservation as VirtualQuery sees it (issue 1701): one allocation from the heap's
//! handle, ROUND(ROUND(initial, 4K) + 1, 64K) bytes when the maximum size is 0, else the maximum
//! (page-rounded). A topic module of its own, so new tests don't append to the shared files.
// provenance: wine-data dlls/kernel32/tests/heap.c test_heap_size and test_heap_sizes (test
// expectations, 3717-3736 and 3789-3815)

use super::*;
use crate::Ptr;
use crate::test_util::in_own_process;

/// Where VirtualQuery writes its MEMORY_BASIC_INFORMATION: inside the "page" mapping below.
const INFO: u32 = 0x1_0100;

/// heap_context of tests_tlj4: room for heaps, the low 64 KB and one page after it mapped.
fn heap_context() -> runtime::Context {
    let ctx = crate::test_util::context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    let mut m = super::mappings();
    m.set_limit(0x800_0000);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    assert!(m.reserve_at("page".into(), 0x10000, 0x1000));
    ctx
}

/// Wine's get_valloc_info: the allocation `p` is in (its base and size, walking its regions
/// from the allocation base while they share it) and its committed bytes.
fn valloc_info(ctx: &mut runtime::Context, p: u32) -> (u32, u32, u32) {
    let query = |ctx: &mut runtime::Context, a: u32| {
        assert_eq!(VirtualQuery(ctx, a, INFO, 28), 28);
        let f: [u32; 7] = std::array::from_fn(|i| ctx.memory.read::<u32>(INFO + 4 * i as u32));
        f // BaseAddress, AllocationBase, AllocationProtect, RegionSize, State, Protect, Type
    };
    let base = query(ctx, p)[1];
    let (mut at, mut committed) = (base, 0);
    loop {
        let f = query(ctx, at);
        if f[1] != base {
            break;
        }
        assert!(f[4] == 0x1000 || f[4] == 0x2000, "state {:#x}", f[4]);
        if f[4] == 0x1000 {
            committed += f[3];
        }
        at += f[3];
    }
    (base, at - base, committed)
}

/// heap.c 3730-3736: HeapCreate(HEAP_NO_SERIALIZE, initial, 0) reserves
/// ROUND(ROUND(initial, 0x1000) + 1, 0x10000) bytes as one allocation at the heap's handle.
#[test]
fn heap_create_reserves_commit_plus_one_rounded_to_64k() {
    in_own_process(
        concat!(
            module_path!(),
            "::heap_create_reserves_commit_plus_one_rounded_to_64k"
        ),
        || {
            let mut ctx = heap_context();
            // (initial size, expected reservation), from test_heap_sizes' list.
            for (initial, expected) in [
                (0, 0x10000),
                (1, 0x10000),
                (0x100, 0x10000),
                (0xfff, 0x10000),
                (0x1000, 0x10000),
                (0xe001, 0x10000),
                (0xf000, 0x10000),
                (0xf001, 0x20000),
                (0xffff, 0x20000),
                (0x10000, 0x20000),
                (0x20fff, 0x30000),
                (0x30001, 0x40000),
                (0x80000, 0x90000),
                (0x150000, 0x160000),
            ] {
                let heap = HeapCreate(&mut ctx, 1, initial, 0);
                assert_ne!(heap, 0);
                let (base, size, committed) = valloc_info(&mut ctx, heap);
                assert_eq!(base, heap, "init size {initial:#x}");
                assert_eq!(size, expected, "init size {initial:#x}");
                assert!(committed > 0, "init size {initial:#x}");
                assert!(HeapDestroy(&mut ctx, heap));
            }
        },
    );
}

/// heap.c 3807-3812: HeapCreate(0, n, n) (a fixed maximum) reserves the maximum, page-rounded.
#[test]
fn heap_create_with_maximum_reserves_it_page_rounded() {
    in_own_process(
        concat!(
            module_path!(),
            "::heap_create_with_maximum_reserves_it_page_rounded"
        ),
        || {
            let mut ctx = heap_context();
            for n in [0x100u32, 0x1000, 0x1100, 0xff00] {
                let heap = HeapCreate(&mut ctx, 0, n, n);
                assert_ne!(heap, 0, "{n:#x}: creation failed");
                let (base, size, _) = valloc_info(&mut ctx, heap);
                assert_eq!(base, heap);
                assert_eq!(size, (n + 0xfff) & !0xfff, "{n:#x}: wrong size");
                assert!(HeapDestroy(&mut ctx, heap));
            }
        },
    );
}

/// Round 1 review (issue 1701): VirtualProtect of a range that starts in the heap's first
/// segment and runs on into the next one (a block straddling them: segments here are carved as
/// one free list) succeeds as it did before the reservation was tracked; HEAP_CREATE_ENABLE_EXECUTE
/// maps the reservation PAGE_EXECUTE_READWRITE (Wine: RtlCreateHeap's
/// get_protection_type(flags), HEAP_CREATE_ENABLE_EXECUTE -> PAGE_EXECUTE_READWRITE); HeapDestroy
/// releases it.
#[test]
fn heap_reservation_protect_execute_destroy() {
    in_own_process(
        concat!(module_path!(), "::heap_reservation_protect_execute_destroy"),
        || {
            let mut ctx = heap_context();
            let old = INFO + 0x40;
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            // Grow the heap past its 64 KB first segment.
            let mut grown = false;
            for _ in 0..64 {
                let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x1000);
                assert_ne!(p, 0);
                if p < heap || p >= heap + 0x10000 {
                    grown = true;
                    break;
                }
            }
            assert!(grown);
            assert!(
                VirtualProtect(&mut ctx, heap + 0xfff0, 0x20, 0x04, old),
                "error {}",
                last_error()
            );
            assert!(HeapDestroy(&mut ctx, heap));
            assert!(
                super::vprot::query(heap).is_none(),
                "HeapDestroy keeps the region"
            );

            let heap = HeapCreate(&mut ctx, 0x0004_0000, 0, 0); // HEAP_CREATE_ENABLE_EXECUTE
            assert_ne!(heap, 0);
            assert_eq!(VirtualQuery(&mut ctx, heap, INFO, 28), 28);
            let rd = |ctx: &runtime::Context, i: u32| ctx.memory.read::<u32>(INFO + 4 * i);
            assert_eq!((rd(&ctx, 2), rd(&ctx, 5)), (0x40, 0x40)); // AllocationProtect, Protect
            assert!(HeapDestroy(&mut ctx, heap));
        },
    );
}

const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;

/// heap.c 437-505 (fixed size heaps): HeapCreate with a maximum makes a heap that doesn't
/// grow. In a 0x20000 one, 0x20000 - 0x800 bytes fit and 0x20000 - 0x400 don't (Wine's
/// sizeof(struct heap), 0x488, comes first); an 8 * 0x20000 one refuses a 4 * 0x20000 block
/// although it would fit (a large block needs a region of its own, which a fixed heap can't
/// get), before and after an 0x20000 block; NULL with ERROR_NOT_ENOUGH_MEMORY. Before, the heap
/// grew past its maximum and all three succeeded (453, 477, 488).
#[test]
fn fixed_heap_refuses_what_its_size_or_a_large_block_needs() {
    in_own_process(
        concat!(
            module_path!(),
            "::fixed_heap_refuses_what_its_size_or_a_large_block_needs"
        ),
        || {
            let mut ctx = heap_context();
            let alloc_size = 0x8000 * 4;
            let heap = HeapCreate(&mut ctx, 0, alloc_size, alloc_size);
            assert!(heap != 0 && heap & 0xffff == 0);
            let fits = alloc_size - (0x400 + 0x100 * 4);
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), fits);
            assert_ne!(p, 0, "heap.c 443");
            assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), fits);
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
            set_last_error(0xdead_beef);
            let too_big = alloc_size - (0x200 + 0x80 * 4);
            assert_eq!(
                HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), too_big),
                0,
                "heap.c 453"
            );
            assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY, "heap.c 454");
            assert!(HeapDestroy(&mut ctx, heap));

            let heap = HeapCreate(&mut ctx, 0, 8 * alloc_size, 8 * alloc_size);
            assert!(heap != 0 && heap & 0xffff == 0);
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0);
            assert_ne!(p, 0);
            assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), 0);
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
            set_last_error(0xdead_beef);
            let large = 4 * alloc_size;
            assert_eq!(
                HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), large),
                0,
                "heap.c 477"
            );
            assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY, "heap.c 478");
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), alloc_size);
            assert_ne!(p, 0);
            assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), alloc_size);
            set_last_error(0xdead_beef);
            assert_eq!(
                HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), large),
                0,
                "heap.c 488"
            );
            assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY, "heap.c 489");
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
            // A block that fits still comes from it after the refusals (heap.c 492-500).
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::ZERO_MEMORY, alloc_size);
            assert_ne!(p, 0);
            assert!(HeapDestroy(&mut ctx, heap));

            // Without a maximum the heap grows: the same large block succeeds.
            let heap = HeapCreate(&mut ctx, 0, 8 * alloc_size, 0);
            assert_ne!(HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), large), 0);
            assert!(HeapDestroy(&mut ctx, heap));
        },
    );
}

/// heap.c 3742-3778 (test_heap_size): a growable HeapCreate heap grows by subheaps that are
/// allocations of their own: the first 0x100000 bytes, each next one twice the last up to
/// 0xfd0000, as VirtualQuery sees the allocation holding each new 0x60000 block. Before, the
/// heap grew by 4 MB segments VirtualQuery didn't know (3770: "got 0x1000").
#[test]
fn growable_heap_grows_by_wine_subheap_sizes() {
    in_own_process(
        concat!(
            module_path!(),
            "::growable_heap_grows_by_wine_subheap_sizes"
        ),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 1, 0, 0);
            assert_ne!(heap, 0);
            let (mut current_base, _, _) = valloc_info(&mut ctx, heap);
            let (mut current_size, mut initial, mut max_reached) = (0, true, false);
            for i in 0..100 {
                let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x60000);
                assert_ne!(p, 0, "i {i}");
                let (base, size, _) = valloc_info(&mut ctx, p);
                if base != current_base {
                    current_base = base;
                    current_size = if initial {
                        0x10_0000
                    } else {
                        (current_size * 2).min(0xfd_0000)
                    };
                    initial = false;
                    max_reached |= current_size == 0xfd_0000;
                }
                assert_eq!(size, current_size, "i {i}, p {p:#x}");
            }
            assert!(max_reached, "the maximum subheap size was reached");
            // HeapDestroy: the subheaps go with the heap.
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x60000);
            assert!(HeapDestroy(&mut ctx, heap));
            assert_eq!(VirtualQuery(&mut ctx, p, INFO, 28), 28);
            assert_ne!(ctx.memory.read::<u32>(INFO + 4), current_base);
        },
    );
}

/// heap.c 3818-3862 (test_HeapSummary): cb must be sizeof(HEAP_SUMMARY) (else FALSE,
/// ERROR_INVALID_PARAMETER); cbAllocated is the live blocks' bytes (a freed one not counted, a
/// 0x60000 one in a subheap counted), cbCommitted >= cbAllocated, cbReserved >= cbCommitted.
/// HeapSummary was missing (3844-3851).
#[test]
fn heap_summary_counts_live_blocks() {
    in_own_process(
        concat!(module_path!(), "::heap_summary_counts_live_blocks"),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            for size in [0x100, 0x200] {
                assert_ne!(HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), size), 0);
            }
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x300);
            assert_ne!(HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x60000), 0);
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
            const SUMMARY: u32 = 0x1_0200;
            for i in 0..5 {
                ctx.memory.write::<u32>(SUMMARY + 4 * i, 0);
            }
            set_last_error(0xdead_beef);
            assert!(!HeapSummary(&mut ctx, heap, 0, SUMMARY));
            assert_eq!(last_error(), 87);
            ctx.memory.write::<u32>(SUMMARY, 20);
            assert!(HeapSummary(&mut ctx, heap, 0, SUMMARY));
            let f = |i: u32| ctx.memory.read::<u32>(SUMMARY + 4 * i);
            assert_eq!(f(1), 0x100 + 0x200 + 0x60000, "cbAllocated");
            assert!(
                f(2) >= f(1) && f(3) >= f(2),
                "committed {:#x} reserved {:#x}",
                f(2),
                f(3)
            );
            // Not a heap: FALSE.
            ctx.memory.write::<u32>(SUMMARY, 20);
            assert!(!HeapSummary(&mut ctx, 0x1234_0000, 0, SUMMARY));
        },
    );
}

/// The hits of the faked! site whose text starts with `what` (crate::faked::snapshot).
fn faked_hits(what: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, _, w, _)| w.starts_with(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

/// A fixed heap's HeapReAlloc to a large block moves it, so it is refused as HeapAlloc's
/// (Wine: RtlReAllocateHeap falls back to an allocation, heap_allocate_large's allocate_region
/// refuses a heap that isn't growable): NULL, ERROR_NOT_ENOUGH_MEMORY, the old block kept.
/// Every fixed-heap refusal is counted for triage (faked!), and HEAP_GENERATE_EXCEPTIONS, on
/// the heap or on the call, is logged as the exception not raised.
#[test]
fn fixed_heap_realloc_to_a_large_block_and_refusals_are_counted() {
    in_own_process(
        concat!(
            module_path!(),
            "::fixed_heap_realloc_to_a_large_block_and_refusals_are_counted"
        ),
        || {
            let mut ctx = heap_context();
            let alloc_size = 0x8000 * 4;
            // HEAP_GENERATE_EXCEPTIONS (4) on the heap.
            let heap = HeapCreate(&mut ctx, 4, 8 * alloc_size, 8 * alloc_size);
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x100);
            assert_ne!(p, 0);
            ctx.memory.write::<u32>(p, 0x1234_5678);
            let fixed = "HeapAlloc/HeapReAlloc: a full fixed-size heap";
            let gen_exc = "HEAP_GENERATE_EXCEPTIONS: a failed HeapAlloc";
            let (fixed0, exc0) = (faked_hits(fixed), faked_hits(gen_exc));
            set_last_error(0xdead_beef);
            let r = HeapReAlloc(
                &mut ctx,
                heap,
                HEAP_FLAGS::empty(),
                Ptr::new(p),
                4 * alloc_size,
            );
            assert_eq!(r, 0);
            assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY);
            assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), 0x100);
            assert_eq!(ctx.memory.read::<u32>(p), 0x1234_5678);
            assert_eq!(faked_hits(fixed), fixed0 + 1);
            assert_eq!(faked_hits(gen_exc), exc0 + 1);
            assert!(HeapDestroy(&mut ctx, heap));

            // No HEAP_GENERATE_EXCEPTIONS on the heap: the call's flag alone counts.
            let heap = HeapCreate(&mut ctx, 0, alloc_size, alloc_size);
            let big = alloc_size - 0x400;
            assert_eq!(HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), big), 0);
            assert_eq!(faked_hits(gen_exc), exc0 + 1);
            assert_eq!(faked_hits(fixed), fixed0 + 2);
            assert_eq!(
                HeapAlloc(&mut ctx, heap, HEAP_FLAGS::GENERATE_EXCEPTIONS, big),
                0
            );
            assert_eq!(faked_hits(gen_exc), exc0 + 2);
        },
    );
}

/// Code in a heap made with HEAP_CREATE_ENABLE_EXECUTE and in a view mapped with FILE_MAP_EXECUTE
/// may run: Microsoft's documentation of HeapCreate and MapViewOfFile; what Wine 12 does with a
/// 64-bit program's is x64/tests/run64/exec.c in deusex-web (issue 3571).
// provenance: clean
#[test]
fn executable_heaps_and_views_hold_code() {
    in_own_process(
        concat!(module_path!(), "::executable_heaps_and_views_hold_code"),
        || {
            let mut ctx = heap_context();
            let runs = |ctx: &runtime::Context, p: u32| {
                assert_ne!(p, 0);
                runtime::interp_api::accepts(ctx, p)
            };
            // (From the first range on, only registered ones are code.)
            let heap = HeapCreate(&mut ctx, 0x0004_0000, 0, 0);
            let block = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 64);
            assert!(runs(&ctx, block), "first segment");
            let grown = (0..12)
                .map(|_| HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x4_0000))
                .last();
            assert!(runs(&ctx, grown.unwrap()), "grown segment");
            let big = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 33 << 20);
            assert!(runs(&ctx, big + (32 << 20)), "a block of its own");

            let plain = HeapCreate(&mut ctx, 0, 0, 0);
            let block = HeapAlloc(&mut ctx, plain, HEAP_FLAGS::empty(), 64);
            assert!(!runs(&ctx, block), "a heap without the flag");

            let none = crate::HANDLE::invalid();
            // PAGE_EXECUTE_READWRITE; FILE_MAP_WRITE without and with FILE_MAP_EXECUTE (one address).
            let map = CreateFileMappingA(&mut ctx, none, 0, 0x40, 0, 0x2000, 0);
            let view = MapViewOfFile(&mut ctx, map, 0x02, 0, 0, 0);
            assert!(!runs(&ctx, view), "view without the flag");
            let view = MapViewOfFile(&mut ctx, map, 0x22, 0, 0, 0);
            assert!(runs(&ctx, view + 0x1000), "executable view");
        },
    );
}
