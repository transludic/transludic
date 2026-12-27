//! A heap's owner, its lock and the table of handles (ticket 2977, step 1): what `by_handle`
//! finds and stops finding, and that the heap's lock alone lets threads share a heap.
// Expected values: none is this heap's own output. A block is inside the range the test gave
// its heap, blocks live at the same time are apart, and a block keeps the bytes written to it
// (what Microsoft documents of HeapAlloc); a new heap over a range hands out the same first
// block as the new heap before it over that range did.

use super::{Guard, Heap, by_handle, shell_at};
use crate::Ptr;
use crate::kernel32::*;
use crate::test_util::{context_with, in_own_process};
use runtime::Memory;
use std::sync::Mutex;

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

/// The error lines logged in this (own-process) test.
static ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Errors;

impl log::Log for Errors {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        if r.level() == log::Level::Error {
            errors().push(r.args().to_string());
        }
    }
    fn flush(&self) {}
}

fn errors() -> std::sync::MutexGuard<'static, Vec<String>> {
    ERRORS.lock().unwrap_or_else(|e| e.into_inner())
}

const PROCESS_HEAP: u32 = 0x20_0000;
/// Guest memory of the tests' own, for the structures the calls fill.
const SCRATCH: u32 = 0x10_0000;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOACCESS: u32 = 998;
/// A last error no call sets.
const UNTOUCHED: u32 = 0xdead_beef;

/// kernel32 with a process heap and room for HeapCreate's, and the error lines collected.
fn process() -> runtime::Context {
    const SIZE: usize = 0x800_0000;
    let ctx = context_with(SIZE);
    assert!(log::set_logger(&Errors).is_ok());
    log::set_max_level(log::LevelFilter::Error);
    init_state(0x40_0000, 0..0);
    let mut m = mappings();
    m.set_limit(SIZE);
    assert!(m.reserve_at("null".into(), 0, 0x1_0000));
    assert!(m.reserve_at("scratch".into(), SCRATCH, 0x1_0000));
    assert!(m.reserve_at("heap".into(), PROCESS_HEAP, 0x4_0000));
    drop(m);
    lock().process_heap = Heap::new(PROCESS_HEAP, 0x4_0000);
    ctx
}

/// A panic in the middle of an update of the heap: its lists are left borrowed for good, so
/// anything that looks at one of them afterwards, to read or to write, panics too.
fn damage(heap: Guard) {
    let update = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        std::mem::forget(heap.freelist.borrow_mut());
        std::mem::forget(heap.segments.borrow_mut());
        std::mem::forget(heap.big.borrow_mut());
        std::mem::forget(heap.padded.borrow_mut());
        panic!("in the middle of an update");
    }));
    assert!(update.is_err());
}

/// `call`'s result and the last error it leaves (UNTOUCHED: it set none).
fn outcome<T>(call: impl FnOnce() -> T) -> (T, u32) {
    set_last_error(UNTOUCHED);
    let result = call();
    (result, last_error())
}

/// After a panic under a heap's lock (its free list or a header may be half written) every call
/// on that heap fails the way Microsoft documents it to fail, none panics, and nothing reads or
/// writes the heap. Other heaps work on, the damaged one can be destroyed, and a heap made after
/// it, in the same shell, works. It is logged once.
// Expected results: Microsoft's documentation of each function's failure (NULL, FALSE, -1; a
// HeapWalk that fails is not one that reached the end, ERROR_NO_MORE_ITEMS). The last errors are
// the ones these functions already leave for a full heap (HeapAlloc), a stray pointer
// (HeapFree, HeapSize) and a handle that is no heap (the others); HeapValidate sets none.
#[test]
fn a_panic_under_a_heaps_lock_stops_its_later_calls() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_panic_under_a_heaps_lock_stops_its_later_calls"
        ),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let none = HEAP_FLAGS::empty();
            let heap = HeapCreate(ctx, 0, 0, 0);
            let other = HeapCreate(ctx, 0, 0, 0);
            let p = HeapAlloc(ctx, heap, none, 100);
            let padded = HeapAlloc(ctx, heap, HEAP_FLAGS::ADD_USER_INFO, 24);
            let mut o = HeapAlloc(ctx, other, none, 100);
            assert!(p != 0 && padded != 0 && o != 0);
            assert!(vprot::query(heap).is_some());
            fill(&mut ctx.memory, p, 100, 0x5a);
            assert!(HeapLock(ctx, heap));
            damage(by_handle(heap).unwrap());
            let bytes = |ctx: &runtime::Context| {
                crate::guest::bytes(&ctx.memory, heap, 0x1_0000).map(<[u8]>::to_vec)
            };
            let before = bytes(ctx);

            // (First, while this thread still has the program's HeapLock: another one's call fails
            // instead of waiting for it.)
            let memory = ctx.memory.unsafe_clone();
            let thread = std::thread::spawn(move || {
                let mut ctx = context_with(0x1_0000);
                ctx.memory = memory;
                ctx.thread_id = 7;
                HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 16)
            });
            assert!(matches!(thread.join(), Ok(0)));
            let bad_handle = (false, ERROR_INVALID_HANDLE);
            assert_eq!(outcome(|| HeapUnlock(ctx, heap)), bad_handle);
            assert_eq!(outcome(|| HeapLock(ctx, heap)), bad_handle);

            // Twice: the first call on the heap and any later one.
            for _ in 0..2 {
                for flags in [
                    none,
                    HEAP_FLAGS::NO_SERIALIZE,
                    HEAP_FLAGS::ZERO_MEMORY,
                    HEAP_FLAGS::ADD_USER_INFO,
                    HEAP_FLAGS::GENERATE_EXCEPTIONS,
                ] {
                    for size in [0, 16, 100, 0x8_0000, 48 << 20, u32::MAX] {
                        assert_eq!(
                            outcome(|| HeapAlloc(ctx, heap, flags, size)),
                            (0, ERROR_NOT_ENOUGH_MEMORY),
                            "HeapAlloc({size:#x})"
                        );
                    }
                }
                for flags in [
                    none,
                    HEAP_FLAGS::REALLOC_IN_PLACE_ONLY,
                    HEAP_FLAGS::GENERATE_EXCEPTIONS,
                ] {
                    for (block, size) in [(p, 0), (p, 50), (p, 100), (p, 5000), (padded, 4000)] {
                        assert_eq!(
                            outcome(|| HeapReAlloc(ctx, heap, flags, Ptr::new(block), size)),
                            (0, ERROR_NOT_ENOUGH_MEMORY),
                            "HeapReAlloc({block:#x}, {size})"
                        );
                    }
                }
                for block in [p, padded] {
                    assert_eq!(
                        outcome(|| HeapFree(ctx, heap, 0, Ptr::new(block))),
                        (false, ERROR_INVALID_PARAMETER)
                    );
                    assert_eq!(
                        outcome(|| HeapSize(ctx, heap, 0, Ptr::new(block))),
                        (u32::MAX, ERROR_INVALID_PARAMETER)
                    );
                }
                for block in [0, p, padded] {
                    assert_eq!(
                        outcome(|| HeapValidate(ctx, heap, 0, block)),
                        (false, UNTOUCHED)
                    );
                }
                assert_eq!(outcome(|| HeapCompact(ctx, heap, 0)).0, 0);
                // HeapWalk from the start and from the block, HeapSummary, HeapCompatibility-
                // Information; ntdll's walk and user info.
                for data in [0, p] {
                    ctx.memory.write::<u32>(SCRATCH, data);
                    ctx.memory.write::<u32>(SCRATCH + 8, 0x0004_0000);
                    assert_eq!(outcome(|| HeapWalk(ctx, heap, SCRATCH)), bad_handle);
                    assert_eq!(
                        crate::ntdll::RtlWalkHeap(ctx, heap, SCRATCH),
                        0xc000_0008 // STATUS_INVALID_HANDLE
                    );
                    assert_eq!(ctx.memory.read::<u32>(SCRATCH), data);
                }
                ctx.memory.write::<u32>(SCRATCH, 20);
                assert_eq!(outcome(|| HeapSummary(ctx, heap, 0, SCRATCH)), bad_handle);
                assert_eq!(
                    outcome(|| HeapQueryInformation(ctx, heap, 0, SCRATCH, crate::Uptr(4), 0)),
                    (false, ERROR_NOACCESS)
                );
                ctx.memory.write::<u32>(SCRATCH, 2);
                assert_eq!(
                    outcome(|| HeapSetInformation(ctx, heap, 0, SCRATCH, 4)),
                    bad_handle
                );
                let (value, flags) = (SCRATCH + 16, SCRATCH + 20);
                assert!(!crate::ntdll::RtlGetUserInfoHeap(
                    ctx, heap, 0, padded, value, flags
                ));
                assert!(!crate::ntdll::RtlSetUserValueHeap(ctx, heap, 0, padded, 9));
                assert!(!crate::ntdll::RtlSetUserFlagsHeap(
                    ctx, heap, 0, padded, 0, 0x200
                ));
                // memstat's numbers: no memory.
                let stat = crate::hooks::heaps().into_iter().find(|h| h.addr == heap);
                let stat = stat.expect("the heap is still listed");
                assert_eq!(stat.stats, (0, 0, 0));
                assert!(stat.segments.is_empty() && stat.big_ranges.is_empty());
                assert_eq!(GetProcessHeaps(ctx, 0, 0), 3);

                // The other heap.
                fill(&mut ctx.memory, o, 100, 0xa5);
                let q = HeapReAlloc(ctx, other, none, Ptr::new(o), 5000);
                assert_eq!(HeapSize(ctx, other, 0, Ptr::new(q)), 5000);
                let r = HeapReAlloc(ctx, other, none, Ptr::new(q), 100);
                assert_eq!(r, q);
                assert!(filled(&ctx.memory, r, 100, 0xa5));
                assert!(HeapValidate(ctx, other, 0, r) && HeapValidate(ctx, other, 0, 0));
                assert!(HeapFree(ctx, other, 0, Ptr::new(r)));
                o = HeapAlloc(ctx, other, none, 100);
                assert_eq!(HeapSize(ctx, other, 0, Ptr::new(o)), 100);
            }
            // Nothing wrote to the damaged heap's memory.
            assert!(filled(&ctx.memory, p, 100, 0x5a));
            assert!(bytes(ctx) == before);
            assert_eq!(errors().len(), 1, "{:?}", *errors());

            // Destroyed, it is no heap any more, and its shell serves the next one.
            let shell = std::ptr::from_ref(shell_at(heap).unwrap());
            assert!(HeapDestroy(ctx, heap));
            assert!(vprot::query(heap).is_none());
            assert!(by_handle(heap).is_none());
            assert_eq!(
                outcome(|| HeapAlloc(ctx, heap, none, 16)),
                (0, ERROR_INVALID_HANDLE)
            );
            assert_eq!(outcome(|| HeapDestroy(ctx, heap)), bad_handle);
            let next = HeapCreate(ctx, 0, 0, 0);
            let n = HeapAlloc(ctx, next, HEAP_FLAGS::ZERO_MEMORY, 100);
            assert_ne!(n, 0);
            assert!(std::ptr::eq(shell, shell_at(next).unwrap()));
            assert_eq!(HeapSize(ctx, next, 0, Ptr::new(n)), 100);
            assert!(HeapValidate(ctx, next, 0, 0));
            assert!(HeapFree(ctx, next, 0, Ptr::new(n)));
            assert!(HeapDestroy(ctx, next) && HeapDestroy(ctx, other));
            assert_eq!(errors().len(), 1, "{:?}", *errors());
        },
    );
}

/// The process heap damaged the same way: the Global and Local functions, which keep their
/// blocks there, fail as Microsoft documents (NULL; GlobalFree the handle it was given;
/// GlobalSize 0), the blocks' bytes stay readable, and a heap HeapCreate made works.
#[test]
fn a_panic_under_the_process_heaps_lock_stops_the_global_functions() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_panic_under_the_process_heaps_lock_stops_the_global_functions"
        ),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let (fixed, moveable) = (GMEM::empty(), GMEM::MOVEABLE);
            let f = GlobalAlloc(ctx, fixed, 100);
            let m = GlobalAlloc(ctx, moveable, 100);
            assert!(f != 0 && m != 0);
            let block = GlobalLock(ctx, m);
            fill(&mut ctx.memory, block, 100, 0x5a);
            assert!(!GlobalUnlock(ctx, m));
            let process = GetProcessHeap(ctx);
            assert_eq!(HeapSize(ctx, process, 0, Ptr::new(f)), 100);
            damage(by_handle(process).unwrap());

            let full = (0, ERROR_NOT_ENOUGH_MEMORY);
            for _ in 0..2 {
                assert_eq!(
                    outcome(|| HeapAlloc(ctx, process, HEAP_FLAGS::empty(), 8)),
                    full
                );
                assert_eq!(outcome(|| GlobalAlloc(ctx, fixed, 8)), full);
                assert_eq!(outcome(|| GlobalAlloc(ctx, moveable, 8)), full);
                assert_eq!(
                    outcome(|| GlobalReAlloc(ctx, f, 200, fixed)),
                    (0, ERROR_INVALID_HANDLE)
                );
                for size in [0, 50, 200] {
                    assert_eq!(outcome(|| GlobalReAlloc(ctx, m, size, moveable)), full);
                }
                for h in [f, m] {
                    assert_eq!(
                        outcome(|| GlobalFree(ctx, Ptr::new(h))),
                        (h, ERROR_INVALID_HANDLE)
                    );
                    assert_eq!(GlobalSize(ctx, h), 0);
                }
                assert_eq!(outcome(|| GlobalHandle(ctx, f)), (0, ERROR_INVALID_HANDLE));
                assert_eq!(GlobalLock(ctx, m), block);
                assert!(filled(&ctx.memory, block, 100, 0x5a));
                assert!(!GlobalUnlock(ctx, m));
            }
            // What the DLLs' own code calls.
            assert_eq!(lock().process_heap.try_alloc(&mut ctx.memory, 8), None);
            lock().process_heap.free(&mut ctx.memory, f);
            assert_eq!(errors().len(), 1, "{:?}", *errors());

            let heap = HeapCreate(ctx, 0, 0, 0);
            assert_ne!(HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 100), 0);
        },
    );
}

/// A damaged heap that is dropped without a call on it since (dsound's or winmm's private one):
/// its lists aren't looked at, and the heap that gets its shell works.
#[test]
fn a_damaged_heap_is_dropped_unread() {
    in_own_process(
        concat!(module_path!(), "::a_damaged_heap_is_dropped_unread"),
        || {
            let mut mem = memory();
            let heap = Heap::new(A, 0x1_0000);
            let first = heap.alloc(&mut mem, 16);
            damage(heap.registered());
            let shell = heap.shell;
            drop(heap);
            assert!(by_handle(A).is_none());
            let next = Heap::new(A, 0x1_0000);
            assert!(std::ptr::eq(shell, next.shell));
            assert!(!next.is_refused());
            assert_eq!(next.alloc(&mut mem, 16), first);

            damage(next.lock());
            assert!(next.is_refused() && next.destroy().is_empty());
            assert_eq!(Heap::new(A, 0x1_0000).alloc(&mut mem, 16), first);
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
