//! A heap's owner, its lock and the table of handles (ticket 2977, step 1): what `by_handle`
//! finds and stops finding, and that the heap's lock alone lets threads share a heap.
// Expected values: none is this heap's own output. A block is inside the range the test gave
// its heap, blocks live at the same time are apart, and a block keeps the bytes written to it
// (what Microsoft documents of HeapAlloc); a new heap over a range hands out the same first
// block as the new heap before it over that range did.

use super::{Heap, by_handle, shell_at};
use crate::test_util::in_own_process;
use runtime::Memory;

const MEMORY: usize = 0x60_0000;
const A: u32 = 0x2_0000;
const B: u32 = 0x5_0000;

/// (The table of handles is the process's: each test in a process of its own.)
fn memory() -> Memory<'static> {
    let mut mem = Memory::leak_new(MEMORY);
    mem.null_page = false;
    mem
}

fn found(handle: u32) -> bool {
    by_handle(handle).is_some_and(|heap| heap.addr == handle)
}

/// A heap is found by its handle once its owner registered it, by that handle only, and no
/// longer once it is dropped; the heap that gets a dropped one's shell is not found under
/// either handle until it is registered itself.
#[test]
fn only_a_registered_heap_is_found() {
    in_own_process(
        concat!(module_path!(), "::only_a_registered_heap_is_found"),
        || {
            let mut mem = memory();
            let heap = Heap::new(A, 0x1_0000);
            assert_eq!(heap.addr, A);
            assert!(!found(A), "a private heap");
            drop(heap.registered());
            assert!(found(A));
            // An address inside the heap, in the same 64 KiB, is not its handle; nor is another
            // 64 KiB's.
            assert!(by_handle(A.wrapping_add(8)).is_none());
            assert!(by_handle(B).is_none());
            assert!(by_handle(u32::MAX).is_none());
            assert!(by_handle(0).is_none());
            // What is found is the heap: a block from it is in the heap's range and live.
            let p = by_handle(A).map_or(0, |h| h.alloc(&mut mem, 64));
            assert!((A..A.wrapping_add(0x1_0000)).contains(&p), "{p:#x}");
            assert!(heap.is_live(&mem, p));
            drop(heap);
            assert!(!found(A), "a dropped heap");
            // (The next heap is given the dropped one's shell.)
            let next = Heap::new(B, 0x1_0000);
            assert!(!found(A));
            assert!(!found(B), "not registered yet");
            drop(next.registered());
            assert!(found(B));
            assert!(!found(A));
        },
    );
}

/// A reader that took a heap's shell from the table just before the heap was dropped, and
/// locks it after the shell was given to a private heap at the same address, finds no heap:
/// the next heap is not registered by its shell's last one.
#[test]
fn a_shell_read_before_its_heap_was_dropped_finds_nothing() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_shell_read_before_its_heap_was_dropped_finds_nothing"
        ),
        || {
            let heap = Heap::new(A, 0x1_0000);
            drop(heap.registered());
            let read = shell_at(A);
            assert!(read.is_some_and(|shell| shell.locked_as(A).is_some()));
            drop(heap);
            assert!(read.is_some_and(|shell| shell.locked_as(A).is_none()));
            let private = Heap::new(A, 0x1_0000);
            assert!(std::ptr::eq(private.shell, read.unwrap_or(private.shell)));
            assert!(read.is_some_and(|shell| shell.locked_as(A).is_none()));
            // (Registered, it is the heap with this handle: the reader may have it.)
            drop(private.registered());
            assert!(read.is_some_and(|shell| shell.locked_as(A).is_some()));
        },
    );
}

/// Two heaps whose handles are in the same 64 KiB share an entry: the one registered last is
/// found, the other again once it is registered again, and dropping the one that doesn't have
/// the entry leaves the other found.
#[test]
fn heaps_in_one_64k_take_turns() {
    in_own_process(
        concat!(module_path!(), "::heaps_in_one_64k_take_turns"),
        || {
            let (low, high) = (A, A.wrapping_add(0x4000));
            let first = Heap::new(low, 0x4000);
            let second = Heap::new(high, 0x4000);
            drop(first.registered());
            assert!(found(low) && !found(high));
            drop(second.registered());
            assert!(found(high) && !found(low));
            drop(first.registered());
            assert!(found(low) && !found(high));
            drop(second);
            assert!(found(low), "the entry was not the dropped heap's");
        },
    );
}

/// A heap replaced by a new one at the same address (as tests replace the process heap): once
/// the new one is registered it is the one found, also after the old one is dropped, and the
/// old one's blocks are not its blocks.
#[test]
fn a_new_heap_at_a_dropped_heaps_address() {
    in_own_process(
        concat!(module_path!(), "::a_new_heap_at_a_dropped_heaps_address"),
        || {
            let mut mem = memory();
            let old = Heap::new(A, 0x1_0000);
            let first = old.registered().alloc(&mut mem, 64);
            assert!(old.is_live(&mem, first));
            let new = Heap::new(A, 0x1_0000);
            drop(new.registered());
            drop(old);
            assert!(found(A));
            // A new heap's first block: where the old heap's first was, which the old heap
            // would not hand out again while it is live.
            let again = by_handle(A).map_or(0, |h| h.alloc(&mut mem, 64));
            assert_eq!(again, first);
            assert!(new.is_live(&mem, again));
        },
    );
}

/// Debug builds: a thread that locks a heap it has locked already is told so (the lock is not
/// re-entrant; it would wait for itself), and the heap works on afterwards.
#[cfg(debug_assertions)]
#[test]
fn a_second_lock_by_its_holder_fails_loudly() {
    in_own_process(
        concat!(module_path!(), "::a_second_lock_by_its_holder_fails_loudly"),
        || {
            let heap = Heap::new(A, 0x1_0000);
            let held = heap.lock();
            let second = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| heap.stats()));
            assert!(second.is_err());
            drop(held);
            let mut mem = memory();
            assert_ne!(heap.alloc(&mut mem, 16), 0);
        },
    );
}

/// A panic while a heap's lock is held (a half-written free list or header) stops later calls on
/// that heap, as it stops later kernel32 calls under the state lock (review heap-2977 M3).
#[test]
fn a_panic_under_a_heaps_lock_stops_its_later_calls() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_panic_under_a_heaps_lock_stops_its_later_calls"
        ),
        || {
            let heap = Heap::new(A, 0x1_0000);
            let mut mem = memory();
            assert_ne!(heap.alloc(&mut mem, 16), 0);
            let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _held = heap.lock();
                panic!("in the middle of an update");
            }));
            assert!(poisoned.is_err());
            let later = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                heap.alloc(&mut memory(), 16)
            }));
            assert!(
                later.is_err(),
                "a heap call went on after a panic under its lock"
            );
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

fn fill(mem: &mut Memory, p: u32, size: u32, byte: u8) {
    for i in 0..size {
        mem.write::<u8>(p.wrapping_add(i), byte);
    }
}

fn filled(mem: &Memory, p: u32, size: u32, byte: u8) -> bool {
    (0..size).all(|i| mem.read::<u8>(p.wrapping_add(i)) == byte)
}

/// Threads that hold nothing but the heap's lock, and that only for each call, allocate from
/// and free to one heap found by its handle: every block keeps the bytes its thread wrote
/// outside the lock, and the blocks live at the end are apart and inside the heap. Meanwhile
/// another thread makes, registers and drops heaps at two other addresses and a fourth looks
/// those handles up: whatever is found under a handle is a heap at that address.
#[test]
fn threads_share_a_heap_by_its_lock() {
    in_own_process(
        concat!(module_path!(), "::threads_share_a_heap_by_its_lock"),
        || {
            const HEAP: u32 = 0x10_0000;
            const SIZE: u32 = 0x40_0000;
            const OTHERS: [u32; 2] = [0x5_0000, 0x6_0000];
            let mut mem = memory();
            let heap = Heap::new(HEAP, SIZE);
            drop(heap.registered());
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let workers: Vec<_> = (0..4u64)
                .map(|t| {
                    let mut mem = mem.unsafe_clone();
                    std::thread::spawn(move || {
                        let mut rng = Rng(0x1234_5678_9abc_def1 ^ t.wrapping_mul(0x9e37_79b9));
                        let mut mine: Vec<(u32, u32, u8)> = Vec::new();
                        for _ in 0..20_000 {
                            if mine.len() < 150 && (mine.is_empty() || rng.below(100) < 55) {
                                let size = rng.below(2000);
                                let byte = rng.next() as u8 | 1;
                                let p = by_handle(HEAP).and_then(|h| h.try_alloc(&mut mem, size));
                                let Some(p) = p else {
                                    return Err("an allocation failed");
                                };
                                fill(&mut mem, p, size, byte);
                                mine.push((p, size, byte));
                            } else {
                                let i = rng.below(mine.len() as u32) as usize;
                                let Some(&(p, size, byte)) = mine.get(i) else {
                                    continue;
                                };
                                if let Some(last) = mine.pop()
                                    && let Some(slot) = mine.get_mut(i)
                                {
                                    *slot = last;
                                }
                                if !filled(&mem, p, size, byte) {
                                    return Err("a block lost its bytes");
                                }
                                let Some(h) = by_handle(HEAP) else {
                                    return Err("the heap was not found");
                                };
                                if h.size(&mut mem, p) != size || !h.free_live(&mut mem, p) {
                                    return Err("a live block was refused");
                                }
                            }
                        }
                        Ok(mine)
                    })
                })
                .collect();
            let maker = {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut made = 0u32;
                    // One round before the first look at `stop`: the workers may be done first.
                    loop {
                        for at in OTHERS {
                            let other = Heap::new(at, 0x1000);
                            drop(other.registered());
                            made = made.wrapping_add(1);
                        }
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                    }
                    made
                })
            };
            let looker = {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut wrong = 0u32;
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        for at in OTHERS {
                            if by_handle(at).is_some_and(|h| h.addr != at) {
                                wrong = wrong.wrapping_add(1);
                            }
                        }
                    }
                    wrong
                })
            };
            let mut live: Vec<(u32, u32, u8)> = Vec::new();
            for worker in workers {
                let done = worker.join();
                assert!(done.is_ok(), "a thread panicked");
                let mine = done.unwrap_or(Err("a thread panicked"));
                assert!(mine.is_ok(), "{:?}", mine.as_ref().err());
                live.extend(mine.unwrap_or_default());
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let made = maker.join().unwrap_or(0);
            assert!(made > 0, "heaps were made meanwhile");
            assert_eq!(looker.join().unwrap_or(u32::MAX), 0);
            live.sort_unstable();
            let mut end = HEAP;
            for &(p, size, byte) in &live {
                assert!(p >= end, "{p:#x} overlaps the block before it");
                assert!(filled(&mem, p, size, byte), "{p:#x} kept its bytes");
                assert!(heap.is_live(&mem, p));
                assert_eq!(heap.size(&mut mem, p), size);
                end = p.wrapping_add(size);
            }
            assert!(end <= HEAP.wrapping_add(SIZE));
        },
    );
}

/// Multi-threaded stress test across small, medium (up to 16 KiB binned) and large (> 16 KiB
/// coalesced) blocks with cross-thread frees, duplicate frees, stray interior pointers and
/// HeapDestroy atomicity.
#[test]
fn threads_cross_free_medium_bins_and_reject_strays() {
    in_own_process(
        concat!(
            module_path!(),
            "::threads_cross_free_medium_bins_and_reject_strays"
        ),
        || {
            const HEAP: u32 = 0x10_0000;
            const SIZE: u32 = 0x40_0000;
            let mut mem = memory();
            let heap = Heap::new(HEAP, SIZE);
            drop(heap.registered());
            let shared: std::sync::Arc<std::sync::Mutex<Vec<(u32, u32, u8)>>> =
                std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let workers: Vec<_> = (0..4u64)
                .map(|t| {
                    let mut mem = mem.unsafe_clone();
                    let shared = shared.clone();
                    std::thread::spawn(move || {
                        let mut rng = Rng(0x55aa_1337_beef_cafe ^ t.wrapping_mul(0x9e37_79b9));
                        for _ in 0..8_000 {
                            if rng.below(100) < 52 {
                                let size = match rng.below(4) {
                                    0 => 16 + rng.below(128),
                                    1 => 1041 + rng.below(8),
                                    2 => 2048 + rng.below(14_000),
                                    _ => 17_000 + rng.below(4096),
                                };
                                let byte = rng.next() as u8 | 1;
                                let p = by_handle(HEAP).and_then(|h| h.try_alloc(&mut mem, size));
                                let Some(p) = p else {
                                    // Pool full transiently; free some shared entries.
                                    continue;
                                };
                                fill(&mut mem, p, size.min(64), byte);
                                let mut q = shared.lock().unwrap_or_else(|e| e.into_inner());
                                q.push((p, size, byte));
                            } else {
                                let item = {
                                    let mut q = shared.lock().unwrap_or_else(|e| e.into_inner());
                                    if q.is_empty() {
                                        None
                                    } else {
                                        let i = rng.below(q.len() as u32) as usize;
                                        Some(q.swap_remove(i))
                                    }
                                };
                                let Some((p, size, byte)) = item else {
                                    continue;
                                };
                                if !filled(&mem, p, size.min(64), byte) {
                                    return Err("cross-thread block corrupted");
                                }
                                let Some(h) = by_handle(HEAP) else {
                                    return Err("heap vanished");
                                };
                                // Interior pointer and double-free must both be rejected.
                                if size >= 16 && h.free_live(&mut mem, p.wrapping_add(8)) {
                                    return Err("interior pointer accepted");
                                }
                                if h.size(&mut mem, p) != size || !h.free_live(&mut mem, p) {
                                    return Err("live block refused");
                                }
                                if h.free_live(&mut mem, p) {
                                    return Err("double free accepted");
                                }
                            }
                        }
                        Ok(())
                    })
                })
                .collect();
            for w in workers {
                let res = w.join().unwrap_or(Err("worker panicked"));
                assert!(res.is_ok(), "{res:?}");
            }
            let remaining = shared.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let mut mem = mem;
            for (p, size, byte) in remaining {
                assert!(filled(&mem, p, size.min(64), byte));
                assert!(heap.free_live(&mut mem, p));
            }
            let segs = heap.destroy();
            assert_eq!(segs.len(), 1);
            assert!(by_handle(HEAP).is_none());
        },
    );
}
