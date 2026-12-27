//! Moveable GlobalAlloc/LocalAlloc handles, checks ported from Wine's kernel32 tests heap.c
//! test_GlobalAlloc (1388-1530) and test_LocalAlloc: the handle is the address of its entry's
//! `ptr` field (`mem_entry_from_HANDLE`), the entry's flags DWORD reads 0xb / 0xf for a 0-byte
//! (discarded) block, 3 | lock count << 16 for a live one, and the block is a process heap block
//! HeapSize sizes exactly (heap.c 1436).

use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x8_0000);
    ctx
}

/// struct mem_entry { UINT_PTR flags; void *ptr; } of a handle: (flags, ptr).
fn entry(ctx: &Context, h: u32) -> (u32, u32) {
    (ctx.memory.read::<u32>(h - 4), ctx.memory.read::<u32>(h))
}

fn process_heap() -> u32 {
    crate::kernel32::lock().process_heap.addr
}

#[test]
fn moveable_handle_points_at_its_block() {
    in_own_process(
        concat!(module_path!(), "::moveable_handle_points_at_its_block"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // heap.c 1388-1408: 0-byte moveable blocks are discarded entries.
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE | GMEM::DISCARDABLE, 0);
            assert_ne!(mem, 0);
            assert_eq!(GlobalSize(ctx, mem), 0);
            assert_eq!(entry(ctx, mem), (0xf, 0));
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, 0);
            assert_eq!(entry(ctx, mem), (0xb, 0));
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);

            for size in [1u32, 0x20, 0x400, 0x8000] {
                // heap.c 1414-1419: a fixed block is 8-aligned.
                let fixed = GlobalAlloc(ctx, GMEM::empty(), size);
                assert_eq!(fixed & 7, 0, "{size:#x}");
                assert_eq!(GlobalFree(ctx, Ptr::new(fixed)), 0);

                // 1424-1436: a handle is 4 mod 8; its ptr is a heap block of exactly `size`.
                let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, size);
                assert_ne!(mem, 0);
                assert_eq!(mem & 7, 4, "{size:#x}");
                let (flags, ptr) = entry(ctx, mem);
                assert_eq!(flags, 3);
                assert_ne!(ptr, 0);
                assert_eq!(
                    HeapSize(ctx, process_heap(), 0, Ptr::new(ptr)),
                    size,
                    "{size:#x}"
                );
                // 1452-1456: GlobalLock gives the block, not the handle.
                let p = GlobalLock(ctx, mem);
                assert_eq!(p, ptr);
                assert_ne!(p, mem);
                assert_eq!(p & 7, 0);
                // 1457-1474: the lock count is the flags' third byte, saturating at 0xff.
                for i in 1u32..0xff {
                    assert_eq!(entry(ctx, mem).0, (i << 16) | 3);
                    assert_ne!(GlobalLock(ctx, mem), 0);
                }
                assert_ne!(GlobalLock(ctx, mem), 0);
                assert_eq!(entry(ctx, mem).0, 0xff_0003);
                for _ in 1..0xff {
                    assert!(GlobalUnlock(ctx, mem));
                }
                assert!(!GlobalUnlock(ctx, mem));
                assert_eq!(entry(ctx, mem).0, 3);
                // 1476-1481: freed, the entry's first DWORD is non-zero and 8-aligned, ptr NULL.
                assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
                let (flags, ptr) = entry(ctx, mem);
                assert_ne!(flags, 0);
                assert_eq!(flags & 7, 0);
                assert_eq!(ptr, 0);

                // 1483-1510: flags and GlobalFlags with GMEM_DISCARDABLE and GMEM_DDESHARE.
                let md = GlobalAlloc(ctx, GMEM::MOVEABLE | GMEM::DISCARDABLE, 0);
                assert_eq!(entry(ctx, md).0, 0xf);
                assert_eq!(GlobalFlags(ctx, md), 0x4000 | 0x100);
                assert_eq!(GlobalFree(ctx, Ptr::new(md)), 0);
                let md = GlobalAlloc(ctx, GMEM::MOVEABLE | GMEM::DISCARDABLE, 1);
                assert_eq!(entry(ctx, md).0, 0x7);
                assert_eq!(GlobalFlags(ctx, md), 0x100);
                assert_eq!(GlobalFree(ctx, Ptr::new(md)), 0);
                let dde = GMEM::from_bits_retain(0x2002 | 0x100);
                let md = GlobalAlloc(ctx, dde, 1);
                assert_eq!(entry(ctx, md).0, 0x8007);
                assert_eq!(GlobalFlags(ctx, md), 0x100 | 0x2000);
                assert_eq!(GlobalFree(ctx, Ptr::new(md)), 0);
            }

            // 1513-1530: GlobalHandle of the block is the handle; GlobalFlags counts locks.
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, 256);
            let p = GlobalLock(ctx, mem);
            assert_eq!(GlobalHandle(ctx, p), mem);
            assert_eq!(GlobalFlags(ctx, mem), 1);
            assert_eq!(GlobalLock(ctx, mem), p);
            assert_eq!(GlobalFlags(ctx, mem), 2);
            assert!(GlobalUnlock(ctx, mem));
            assert!(!GlobalUnlock(ctx, mem));
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
        },
    );
}

/// A moveable block keeps its handle when GlobalReAlloc moves its memory (Windows; Wine
/// LocalReAlloc stores the new block in the same entry); size 0 with GMEM_MOVEABLE discards an
/// unlocked block (GlobalSize 0, entry ptr NULL, GMEM_DISCARDED) and a later size brings it back.
#[test]
fn moveable_realloc_keeps_the_handle() {
    in_own_process(
        concat!(module_path!(), "::moveable_realloc_keeps_the_handle"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, 16);
            let p = GlobalLock(ctx, mem);
            ctx.memory[p..][..16].fill(0x5a);
            assert!(!GlobalUnlock(ctx, mem));
            // A neighbour so the growth has to move the block.
            let fence = GlobalAlloc(ctx, GMEM::empty(), 16);
            assert_eq!(GlobalReAlloc(ctx, mem, 0x4000, GMEM::MOVEABLE), mem);
            let q = entry(ctx, mem).1;
            assert!(ctx.memory[q..][..16].iter().all(|&b| b == 0x5a));
            assert_eq!(GlobalSize(ctx, mem), 0x4000);
            // heap.c 1376-1378: GlobalReAlloc(mem, 0, GMEM_MOVEABLE) keeps mem, size 0.
            assert_eq!(GlobalReAlloc(ctx, mem, 0, GMEM::MOVEABLE), mem);
            assert_eq!(GlobalSize(ctx, mem), 0);
            assert_eq!(entry(ctx, mem), (0xb, 0));
            assert_eq!(GlobalFlags(ctx, mem), 0x4000);
            assert_eq!(GlobalLock(ctx, mem), 0);
            assert_eq!(crate::kernel32::last_error(), 157); // ERROR_DISCARDED
            assert_eq!(GlobalReAlloc(ctx, mem, 10, GMEM::MOVEABLE), mem);
            assert_eq!(GlobalSize(ctx, mem), 10);
            assert_eq!(entry(ctx, mem).0, 3);
            // A locked block can't be discarded (Wine dlls/kernel32/heap.c GlobalReAlloc).
            assert_ne!(GlobalLock(ctx, mem), 0);
            assert_eq!(GlobalReAlloc(ctx, mem, 0, GMEM::MOVEABLE), 0);
            assert!(!GlobalUnlock(ctx, mem));
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
            // heap.c 1385: a freed handle is no longer a block.
            assert_eq!(GlobalSize(ctx, mem), 0);
            assert_eq!(GlobalFree(ctx, Ptr::new(fence)), 0);
        },
    );
}

/// LocalAlloc's moveable blocks are the same handles; LocalUnlock of a fixed block is FALSE with
/// ERROR_NOT_LOCKED while GlobalUnlock's is TRUE; LocalFlags adds LMEM_DISCARDABLE (0xf00);
/// LocalHandle(NULL) is ERROR_INVALID_PARAMETER (Wine dlls/kernel32/heap.c, kernelbase/memory.c;
/// heap.c test_LocalAlloc).
#[test]
fn local_moveable_and_fixed() {
    in_own_process(
        concat!(module_path!(), "::local_moveable_and_fixed"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let fixed = LocalAlloc(ctx, 0, 0);
            assert_ne!(fixed, 0);
            assert_eq!(LocalSize(ctx, fixed), 0);
            crate::kernel32::set_last_error(0);
            assert!(!LocalUnlock(ctx, fixed));
            assert_eq!(crate::kernel32::last_error(), 158);
            assert!(GlobalUnlock(ctx, fixed));
            assert_eq!(LocalHandle(ctx, fixed), fixed);
            assert_eq!(LocalFree(ctx, fixed), 0);

            let mem = LocalAlloc(ctx, 0x2 | 0xf00, 8); // LMEM_MOVEABLE | LMEM_DISCARDABLE
            assert_eq!(mem & 7, 4);
            assert_eq!(LocalSize(ctx, mem), 8);
            assert_eq!(LocalFlags(ctx, mem), 0xf00);
            let p = LocalLock(ctx, mem);
            assert_eq!(LocalHandle(ctx, p), mem);
            assert!(!LocalUnlock(ctx, mem));
            assert_eq!(LocalFree(ctx, mem), 0);

            crate::kernel32::set_last_error(0);
            assert_eq!(LocalHandle(ctx, 0), 0);
            assert_eq!(crate::kernel32::last_error(), 87);
        },
    );
}

/// GlobalLock of a freed moveable handle is NULL with ERROR_INVALID_HANDLE (Wine
/// kernelbase/memory.c LocalLock: unsafe_mem_from_HLOCAL fails on an unused entry), never a
/// pointer into the handle table; a readable 4-mod-8 address outside the table that is no
/// handle (resource data) is returned as it is (faked differs: Windows gives NULL).
#[test]
fn lock_of_freed_handle_and_non_handle() {
    in_own_process(
        concat!(module_path!(), "::lock_of_freed_handle_and_non_handle"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, 16);
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
            crate::kernel32::set_last_error(0);
            assert_eq!(GlobalLock(ctx, mem), 0);
            assert_eq!(crate::kernel32::last_error(), 6);
            // An address 4 mod 8 in guest memory, outside the table and the heap.
            let other = 0x1004;
            assert_eq!(GlobalLock(ctx, other), other);
        },
    );
}

/// MAX_CHUNKS is a literal: it must stay MAX_MEM_HANDLES / CHUNK (Wine's table size).
#[test]
fn max_chunks_covers_max_mem_handles() {
    assert_eq!(
        hlocal::MAX_CHUNKS as u64 * u64::from(hlocal::CHUNK),
        u64::from(hlocal::MAX_MEM_HANDLES)
    );
}

/// GlobalUnlock of a freed or invalid handle (4 mod 8) is TRUE with ERROR_INVALID_HANDLE on
/// Windows (heap.c 1586-1589 and 1620-1623, todo_wine: Wine's is FALSE), and of a value 0 mod 8
/// TRUE with the last error untouched (heap.c 1662-1664, invalid_ptr); values neither 0 nor 4
/// mod 8 take LocalUnlock's path in Wine (dlls/kernel32/heap.c GlobalUnlock,
/// unsafe_ptr_from_HLOCAL NULL): FALSE, ERROR_INVALID_HANDLE (memory.c LocalUnlock). NULL: TRUE,
/// error untouched, by Windows' 0-mod-8 rule (Wine: FALSE, 6; no test checks NULL).
/// LocalUnlock of any of them stays FALSE.
#[test]
fn global_unlock_of_freed_and_invalid() {
    in_own_process(
        concat!(module_path!(), "::global_unlock_of_freed_and_invalid"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, 16);
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
            let invalid = 0xdeadbee0 + 4;
            // (h, GlobalUnlock's result, its last error)
            let cases = [
                (mem, true, 6),
                (invalid, true, 6),
                (0x1004, true, 6),
                (0xdeadbee0, true, 0xdeadbeef),
                (0, true, 0xdeadbeef),
                (0x1001, false, 6),
                (0x1002, false, 6),
            ];
            for (h, ret, err) in cases {
                crate::kernel32::set_last_error(0xdeadbeef);
                assert_eq!(GlobalUnlock(ctx, h), ret, "{h:#x}");
                assert_eq!(crate::kernel32::last_error(), err, "{h:#x}");
                if h & 7 == 0 && h != 0 {
                    continue; // LocalUnlock of a pointer is ERROR_NOT_LOCKED
                }
                crate::kernel32::set_last_error(0xdeadbeef);
                assert!(!LocalUnlock(ctx, h), "{h:#x}");
                assert_eq!(crate::kernel32::last_error(), 6, "{h:#x}");
            }
            // A live moveable handle still unlocks as LocalUnlock: FALSE, ERROR_NOT_LOCKED.
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, 16);
            crate::kernel32::set_last_error(0);
            assert!(!GlobalUnlock(ctx, mem));
            assert_eq!(crate::kernel32::last_error(), 158);
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
        },
    );
}

/// GlobalReAlloc(GMEM_MODIFY | GMEM_MOVEABLE) of a fixed block: a new moveable handle whose
/// block is a copy of the fixed one, of its old size, the fixed block freed (heap.c 1727-1772:
/// entry flags 0x3 / 0x7 with GMEM_DISCARDABLE, size unchanged; entry.ptr != mem at 1743 and
/// 1772 is todo_wine: Windows moves the data, Wine keeps the block).
#[test]
fn modify_moveable_copies_a_fixed_block() {
    in_own_process(
        concat!(module_path!(), "::modify_moveable_copies_a_fixed_block"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for (extra, want) in [(GMEM::empty(), 3), (GMEM::DISCARDABLE, 7)] {
                let fixed = GlobalAlloc(ctx, GMEM::empty(), 16);
                ctx.memory[fixed..][..16].fill(0x5a);
                let flags = GMEM::MODIFY | GMEM::MOVEABLE | extra;
                let mem = GlobalReAlloc(ctx, fixed, 512, flags);
                assert_eq!(mem & 7, 4);
                let (f, ptr) = entry(ctx, mem);
                assert_eq!(f & 0x7fff, want);
                assert_ne!(ptr, fixed);
                assert_eq!(GlobalSize(ctx, mem), 16);
                assert!(ctx.memory[ptr..][..16].iter().all(|&b| b == 0x5a));
                assert_eq!(GlobalHandle(ctx, ptr), mem);
                assert!(
                    !crate::kernel32::lock()
                        .process_heap
                        .is_live(&ctx.memory, fixed)
                );
                assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
            }
        },
    );
}

/// Discarding a moveable block (GlobalReAlloc(mem, 0, GMEM_MOVEABLE)) whose block the program
/// already HeapFreed frees nothing (Wine's HeapFree validates): no double free handing one
/// block out twice. LocalHandle of the reused block isn't the stale handle.
#[test]
fn discard_of_a_freed_block_frees_nothing() {
    in_own_process(
        concat!(module_path!(), "::discard_of_a_freed_block_frees_nothing"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mem = GlobalAlloc(ctx, GMEM::MOVEABLE, 16);
            let p = entry(ctx, mem).1;
            assert!(HeapFree(ctx, process_heap(), 0, Ptr::new(p)));
            assert_eq!(GlobalReAlloc(ctx, mem, 0, GMEM::MOVEABLE), mem);
            assert_eq!(entry(ctx, mem), (0xb, 0));
            let a = GlobalAlloc(ctx, GMEM::empty(), 16);
            let b = GlobalAlloc(ctx, GMEM::empty(), 16);
            assert_ne!(a, 0);
            assert_ne!(a, b);
            // The stale handle doesn't own the freed (maybe reused) block any more.
            assert_eq!(GlobalHandle(ctx, a), a);
            assert_eq!(GlobalHandle(ctx, b), b);
            assert_eq!(GlobalFree(ctx, Ptr::new(mem)), 0);
        },
    );
}

/// H24: concurrent `GlobalLock`/`GlobalUnlock` on the same moveable handle under
/// `THESEUS_STRICT_LOCKS=1` preserves exact lock counts without lost updates or lock-rank
/// inversions.
#[test]
fn h24_concurrent_global_lock_unlock_preserves_exact_count() {
    use crate::test_util::{context, in_own_process_with_env};
    use runtime::Memory;
    use std::sync::{Arc, Barrier};

    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h24_concurrent_global_lock_unlock_preserves_exact_count"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = Memory::leak_new(1 << 20);
            mem.null_page = false;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x8_0000);
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            let h = GlobalAlloc(&mut main_ctx, GMEM::MOVEABLE, 64);
            assert_ne!(h, 0);

            const THREADS: usize = 4;
            const PER_THREAD: u32 = 50; // 4 * 50 = 200 <= 255 (u8 lock count)
            let start_bar = Arc::new(Barrier::new(THREADS));
            let mid_bar = Arc::new(Barrier::new(THREADS));
            let mut handles = Vec::new();
            for tid in 0..THREADS {
                let wmem = mem.unsafe_clone();
                let sb = start_bar.clone();
                let mb = mid_bar.clone();
                handles.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = wmem;
                    ctx.thread_id = 10 + tid as u32;
                    sb.wait();
                    for _ in 0..PER_THREAD {
                        let p = GlobalLock(&mut ctx, h);
                        assert_ne!(p, 0);
                    }
                    mb.wait();
                    assert_eq!(
                        GlobalFlags(&mut ctx, h) & 0xff,
                        (THREADS as u32) * PER_THREAD,
                        "H24: concurrent GlobalLock lost lock-count increments"
                    );
                    mb.wait();
                    for _ in 0..PER_THREAD {
                        let _ = GlobalUnlock(&mut ctx, h);
                    }
                }));
            }
            for t in handles {
                t.join().unwrap();
            }
            assert_eq!(
                GlobalFlags(&mut main_ctx, h) & 0xff,
                0,
                "H24: concurrent GlobalUnlock left non-zero lock count"
            );
            assert_eq!(GlobalFree(&mut main_ctx, Ptr::new(h)), 0);
        },
    );
}

/// H25: `GlobalFree` and `GlobalReAlloc(GMEM_MODIFY | GMEM_MOVEABLE)` remove the block's owner
/// entry BEFORE freeing the heap block (all under one `HLOCAL` lock), so concurrent `GlobalAlloc`
/// reusing the freed address never loses its `GlobalHandle` owner mapping.
#[test]
fn h25_concurrent_global_free_realloc_and_alloc_preserve_owner() {
    use crate::test_util::{context, in_own_process_with_env};
    use runtime::Memory;
    use std::sync::{Arc, Barrier};

    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h25_concurrent_global_free_realloc_and_alloc_preserve_owner"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = Memory::leak_new(2 << 20);
            mem.null_page = false;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x10_0000);
            crate::gil::first_thread();

            const THREADS: usize = 4;
            const ROUNDS: usize = 150;
            let bar = Arc::new(Barrier::new(THREADS));
            let mut workers = Vec::new();
            for tid in 0..THREADS {
                let wmem = mem.unsafe_clone();
                let bar = bar.clone();
                workers.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = wmem;
                    ctx.thread_id = 20 + tid as u32;
                    bar.wait();
                    for r in 0..ROUNDS {
                        if (tid + r) % 2 == 0 {
                            // Fixed alloc -> convert to moveable -> verify GlobalHandle -> free.
                            let fixed = GlobalAlloc(&mut ctx, GMEM::empty(), 64);
                            assert_ne!(fixed, 0);
                            let h =
                                GlobalReAlloc(&mut ctx, fixed, 64, GMEM::MODIFY | GMEM::MOVEABLE);
                            assert_ne!(h, 0);
                            let p = GlobalLock(&mut ctx, h);
                            assert_ne!(p, 0);
                            assert_eq!(
                                GlobalHandle(&mut ctx, p),
                                h,
                                "H25: GlobalHandle lost owner after fixed_to_moveable"
                            );
                            assert!(!GlobalUnlock(&mut ctx, h));
                            assert_eq!(GlobalFree(&mut ctx, Ptr::new(h)), 0);
                        } else {
                            // Moveable alloc -> verify GlobalHandle -> realloc -> free (fixed & moveable mix).
                            let h = GlobalAlloc(&mut ctx, GMEM::MOVEABLE, 64);
                            assert_ne!(h, 0);
                            let p = GlobalLock(&mut ctx, h);
                            assert_ne!(p, 0);
                            assert_eq!(
                                GlobalHandle(&mut ctx, p),
                                h,
                                "H25: GlobalHandle lost owner on reused address"
                            );
                            assert!(!GlobalUnlock(&mut ctx, h));
                            let h2 = GlobalReAlloc(&mut ctx, h, 96, GMEM::MOVEABLE);
                            assert_eq!(h2, h);
                            let p2 = GlobalLock(&mut ctx, h);
                            assert_ne!(p2, 0);
                            assert_eq!(GlobalHandle(&mut ctx, p2), h);
                            assert!(!GlobalUnlock(&mut ctx, h));
                            assert_eq!(GlobalFree(&mut ctx, Ptr::new(h)), 0);

                            let fixed = GlobalAlloc(&mut ctx, GMEM::empty(), 64);
                            assert_ne!(fixed, 0);
                            assert_eq!(GlobalHandle(&mut ctx, fixed), fixed);
                            assert_eq!(GlobalFree(&mut ctx, Ptr::new(fixed)), 0);
                        }
                    }
                }));
            }
            for w in workers {
                w.join().unwrap();
            }
        },
    );
}
