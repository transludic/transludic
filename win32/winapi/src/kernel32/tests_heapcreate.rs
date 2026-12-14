//! HeapCreate's reservation as VirtualQuery sees it (issue 1701): one allocation from the heap's
//! handle, ROUND(ROUND(initial, 4K) + 1, 64K) bytes when the maximum size is 0, else the maximum
//! (page-rounded). A topic module of its own, so new tests don't append to the shared files.
// provenance: wine-data dlls/kernel32/tests/heap.c test_heap_size and test_heap_sizes (test
// expectations, 3717-3736 and 3789-3815)

use super::*;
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
