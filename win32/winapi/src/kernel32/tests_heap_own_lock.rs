//! Ticket 2977, step 1: a heap has a lock of its own, and the Heap* functions find a heap by
//! its handle without kernel32's state lock once the handle has been asked for
//! (heap/owner.rs). The handle rules stay as they were: a destroyed handle is no heap, heaps
//! whose handles share 64 KiB are told apart, and threads that hold no other lock share a heap.
// Expected values: what these functions did before the change. Every test here but the first,
// and without the last one's count of state locks, passes on the commit before it (run so:
// the commit's message). The refusals themselves are older tests' (heap.rs's
// heap_functions_refuse_unknown_handles, tests_heap_validate, tests_heap_fragmented, with their
// sources); HeapSize is the size asked, a block keeps its bytes and live blocks are apart by
// Microsoft's documentation of HeapAlloc and HeapSize. The first test's counts are the
// design's (ticket 2977: kernel32's lock for a handle's first use only).
use super::*;
use crate::Ptr;
use crate::heap::Heap;
use crate::test_util::{context_with, in_own_process};

const MEMORY: usize = 0x800_0000;
/// Where one test places two small heaps in one 64 KiB.
const TWO: u32 = 0x30_0000;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// An address space with page 0 reserved (HeapCreate maps its heaps above it) and the process
/// heap in a region of its own, as tests_heap_validate's.
fn setup() -> runtime::Context {
    let ctx = context_with(MEMORY);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(MEMORY);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
        assert!(m.reserve_at("two heaps".into(), TWO, 0x1_0000));
    }
    lock().process_heap = Heap::new(0x20_0000, 0x4_0000);
    ctx
}

fn locks() -> u64 {
    state::LOCKS_TAKEN.get()
}

/// kernel32's state lock is taken the first time a heap's handle is used and not after, by
/// any of the functions a program calls often; the process heap's handle likewise.
#[test]
fn the_state_lock_is_taken_for_a_handles_first_use_only() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_state_lock_is_taken_for_a_handles_first_use_only"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let process = GetProcessHeap(ctx);
            for heap in [HeapCreate(ctx, 0, 0, 0), process] {
                assert_ne!(heap, 0);
                let before = locks();
                let first = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 100);
                assert_ne!(first, 0);
                assert_eq!(
                    locks(),
                    before.wrapping_add(1),
                    "the first use asks the owner"
                );
                let before = locks();
                let p = HeapAlloc(ctx, heap, HEAP_FLAGS::ZERO_MEMORY, 200);
                assert_ne!(p, 0);
                assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), 200);
                assert!(HeapValidate(ctx, heap, 0, p));
                let q = HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), 5000);
                assert_ne!(q, 0);
                assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(q)), 5000);
                assert!(HeapFree(ctx, heap, 0, Ptr::new(q)));
                assert!(HeapFree(ctx, heap, 0, Ptr::new(first)));
                assert_eq!(locks(), before, "found by its handle");
            }
        },
    );
}

/// After HeapDestroy the handle is no heap for any of the functions, though it was found by
/// its handle before; another heap goes on working.
#[test]
fn a_destroyed_heaps_handle_is_no_heap() {
    in_own_process(
        concat!(module_path!(), "::a_destroyed_heaps_handle_is_no_heap"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, 0, 0, 0);
            let other = HeapCreate(ctx, 0, 0, 0);
            let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 64);
            let o = HeapAlloc(ctx, other, HEAP_FLAGS::empty(), 64);
            assert!(p != 0 && o != 0);
            assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), 64);
            assert!(HeapDestroy(ctx, heap));

            set_last_error(0xdead_beef);
            assert_eq!(HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 16), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(
                HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), 32),
                0
            );
            assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), u32::MAX);
            assert!(!HeapFree(ctx, heap, 0, Ptr::new(p)));
            assert!(!HeapValidate(ctx, heap, 0, 0));
            assert!(!HeapDestroy(ctx, heap));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);

            assert_eq!(HeapSize(ctx, other, 0, Ptr::new(o)), 64);
            assert!(HeapFree(ctx, other, 0, Ptr::new(o)));
            assert!(HeapDestroy(ctx, other));
        },
    );
}

/// Two fixed heaps of two pages each with their handles in the same 64 KiB, and so one entry of
/// the table between them (HeapCreate's own heaps start 64 KiB apart, as on Windows; these
/// are placed by hand): used in turn, each hands out its own blocks and refuses the other's.
#[test]
fn heaps_whose_handles_share_64k_stay_apart() {
    in_own_process(
        concat!(module_path!(), "::heaps_whose_handles_share_64k_stay_apart"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            const SIZE: u32 = 0x2000;
            let (a, b) = (TWO, TWO.wrapping_add(SIZE));
            for at in [a, b] {
                lock().heaps.insert(Heap::new(at, SIZE));
            }
            // (What HeapCreate makes is never this close.)
            let created = [(); 2].map(|()| HeapCreate(ctx, 0, 0x1000, SIZE));
            assert!(created.iter().all(|h| h.trailing_zeros() >= 16));
            assert_ne!(created.first(), created.get(1));
            let mut blocks = Vec::new();
            for round in 0..8u8 {
                for heap in [a, b] {
                    let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 0x40);
                    assert!(
                        (heap..heap.wrapping_add(SIZE)).contains(&p),
                        "{p:#x} of {heap:#x}"
                    );
                    ctx.memory.write::<u8>(p, round);
                    blocks.push((heap, p, round));
                }
            }
            for &(heap, p, round) in &blocks {
                let other = if heap == a { b } else { a };
                assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), 0x40);
                assert_eq!(ctx.memory.read::<u8>(p), round);
                set_last_error(0xdead_beef);
                assert_eq!(HeapSize(ctx, other, 0, Ptr::new(p)), u32::MAX);
                assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
                assert!(!HeapFree(ctx, other, 0, Ptr::new(p)));
                assert!(HeapValidate(ctx, heap, 0, p));
                assert!(!HeapValidate(ctx, other, 0, p));
            }
            for &(heap, p, _) in &blocks {
                assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
            }
            assert!(HeapDestroy(ctx, a));
            assert_eq!(HeapAlloc(ctx, a, HEAP_FLAGS::empty(), 0x40), 0);
            assert_ne!(HeapAlloc(ctx, b, HEAP_FLAGS::empty(), 0x40), 0);
        },
    );
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next().checked_rem(n).unwrap_or(0)
    }
}

fn fill(ctx: &mut runtime::Context, p: u32, size: u32, byte: u8) {
    for i in (0..size).step_by(61) {
        ctx.memory.write::<u8>(p.wrapping_add(i), byte);
    }
}

fn filled(ctx: &runtime::Context, p: u32, size: u32, byte: u8) -> bool {
    (0..size)
        .step_by(61)
        .all(|i| ctx.memory.read::<u8>(p.wrapping_add(i)) == byte)
}

/// Threads that take no lock of their own around their calls (not the winapi lock, not
/// kernel32's: host threads in the default threading mode) share one growable heap through
/// HeapAlloc, HeapSize, HeapReAlloc and HeapFree. Each block keeps the bytes its thread wrote
/// between the calls, HeapSize is the size asked, and the blocks live at the end are apart.
#[test]
fn threads_without_another_lock_share_a_heap() {
    in_own_process(
        concat!(
            module_path!(),
            "::threads_without_another_lock_share_a_heap"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, 0, 0, 0);
            // (Asked for once: the threads find it by its handle.)
            let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 8);
            assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
            let threads: Vec<_> = (0..4u64)
                .map(|t| {
                    let memory = ctx.memory.unsafe_clone();
                    std::thread::spawn(move || {
                        let mut ctx = crate::test_util::context();
                        ctx.memory = memory;
                        let ctx = &mut ctx;
                        let before = locks();
                        let mut rng = Rng(0x0fed_cba9_8765_4321 ^ t.wrapping_mul(0x9e37_79b9));
                        let mut mine: Vec<(u32, u32, u8)> = Vec::new();
                        for _ in 0..8000 {
                            let roll = rng.below(100);
                            let i = rng.below(mine.len().max(1) as u32) as usize;
                            if mine.len() < 120 && (mine.is_empty() || roll < 50) {
                                let size = rng.below(12_000);
                                let byte = rng.next() as u8 | 1;
                                let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), size);
                                if p == 0 {
                                    return Err("HeapAlloc failed");
                                }
                                fill(ctx, p, size, byte);
                                mine.push((p, size, byte));
                            } else if roll < 65 {
                                let Some(&(p, size, byte)) = mine.get(i) else {
                                    continue;
                                };
                                let new = rng.below(12_000);
                                let q =
                                    HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), new);
                                if q == 0 || !filled(ctx, q, size.min(new), byte) {
                                    return Err("HeapReAlloc lost the block or its bytes");
                                }
                                fill(ctx, q, new, byte);
                                if let Some(slot) = mine.get_mut(i) {
                                    *slot = (q, new, byte);
                                }
                            } else {
                                let Some(&(p, size, byte)) = mine.get(i) else {
                                    continue;
                                };
                                if let Some(last) = mine.pop()
                                    && let Some(slot) = mine.get_mut(i)
                                {
                                    *slot = last;
                                }
                                if !filled(ctx, p, size, byte) {
                                    return Err("a block lost its bytes");
                                }
                                if HeapSize(ctx, heap, 0, Ptr::new(p)) != size
                                    || !HeapFree(ctx, heap, 0, Ptr::new(p))
                                {
                                    return Err("a live block was refused");
                                }
                            }
                        }
                        if locks() != before {
                            return Err("kernel32's state lock was taken");
                        }
                        Ok(mine)
                    })
                })
                .collect();
            let mut live: Vec<(u32, u32, u8)> = Vec::new();
            for thread in threads {
                let done = thread.join();
                assert!(done.is_ok(), "a thread panicked");
                let mine = done.unwrap_or(Err("a thread panicked"));
                assert!(mine.is_ok(), "{:?}", mine.as_ref().err());
                live.extend(mine.unwrap_or_default());
            }
            live.sort_unstable();
            let mut end = 0;
            for &(p, size, byte) in &live {
                assert!(p >= end, "{p:#x} overlaps the block before it");
                assert!(filled(ctx, p, size, byte), "{p:#x} kept its bytes");
                assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), size);
                assert!(HeapValidate(ctx, heap, 0, p));
                end = p.wrapping_add(size);
            }
            assert!(HeapValidate(ctx, heap, 0, 0));
            assert!(HeapDestroy(ctx, heap));
        },
    );
}

/// HeapDestroy while another thread allocates from and grows the same heap (review heap-2977
/// M2): afterwards every call on the handle fails, and VirtualQuery finds none of the memory any
/// of that thread's blocks were in, however the two interleaved (a segment grown between
/// HeapDestroy's reading the segments and its drop stayed reported).
#[test]
fn a_heap_destroyed_while_another_thread_grows_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_heap_destroyed_while_another_thread_grows_it"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let heap = HeapCreate(ctx, 0, 0, 0);
            // (Asked for once: the thread finds it by its handle.)
            let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 8);
            assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
            let memory = ctx.memory.unsafe_clone();
            let grower = std::thread::spawn(move || {
                let mut ctx = crate::test_util::context();
                ctx.memory = memory;
                // Blocks below the big-block size, so that the heap grows by segments.
                (0..400)
                    .map(|_| HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x3000))
                    .filter(|&p| p != 0)
                    .collect::<Vec<u32>>()
            });
            assert!(HeapDestroy(ctx, heap));
            let got = grower.join();
            assert!(got.is_ok(), "the growing thread panicked");
            for p in got.unwrap_or_default() {
                assert!(
                    vprot::query(p).is_none(),
                    "{p:#x}: the destroyed heap's memory is still reported"
                );
            }
            set_last_error(0);
            assert_eq!(HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 16), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert!(!HeapDestroy(ctx, heap));
        },
    );
}
