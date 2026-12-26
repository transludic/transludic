//! A heap whose free space is in thousands of separate ranges over several grown segments, as a
//! program leaves it that frees every other block of a size the exact-size bins don't hold: the
//! blocks handed out stay apart and whole, HeapSize, HeapValidate and HeapWalk agree with what
//! was allocated, freed blocks are refused, and guest threads in parallel share it.
// Expected values: what Microsoft documents of the calls (HeapAlloc: at least the bytes asked,
// zeroed with HEAP_ZERO_MEMORY; HeapSize: the size asked; HeapReAlloc: the contents kept up to
// the smaller size; HeapWalk: each block once) and Wine: dlls/ntdll/heap.c (blocks 8-byte
// aligned on i386; heap_validate_ptr TRUE for a used block only; RtlFreeHeap and RtlSizeHeap of
// a freed block STATUS_INVALID_PARAMETER by unsafe_block_from_ptr; RtlWalkHeap goes through a
// subheap's blocks by address). Nothing here is read from this heap's own output.
use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};
use std::collections::BTreeMap;

const MEMORY: usize = 0x2000_0000;
/// Scratch guest memory for HeapWalk's PROCESS_HEAP_ENTRY.
const ENTRY: u32 = 0x1_0100;
const REGION: u32 = 0x1;
const UNCOMMITTED: u32 = 0x2;
const BUSY: u32 = 0x4;
const NO_SERIALIZE: u32 = 0x1;
/// Blocks this large are regions of their own on Windows (Wine: heap.c
/// HEAP_MIN_LARGE_BLOCK_SIZE, about 0x7f000 bytes).
const LARGE: u32 = 0x7_f000;
const KEPT: u32 = 0xdead_beef;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NO_MORE_ITEMS: u32 = 259;

/// An address space with page 0 reserved, a scratch page, and the process heap in a region of
/// its own.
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

/// The same sequence every run (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
    /// Mostly sizes just over the largest exact-size bin's, where a freed block is a free range
    /// of its own; some small, some of tens of kilobytes, a few of half a megabyte.
    fn size(&mut self) -> u32 {
        match self.below(100) {
            0..=59 => 16_385 + self.below(400),
            60..=84 => self.below(300),
            85..=94 => 1500 + self.below(6000),
            95..=98 => 10_000 + self.below(30_000),
            _ => 0x8_0000 + self.below(0x1000),
        }
    }
}

/// The live blocks: address to size and fill byte.
type Live = BTreeMap<u32, (u32, u8)>;

/// The bytes of a block that are filled and checked: all of a small one, both ends of others.
fn sample(size: u32) -> impl Iterator<Item = u32> {
    let edge = if size <= 2048 { size } else { 64 };
    (0..edge.min(size)).chain(size.saturating_sub(edge).max(edge)..size)
}

fn fill(ctx: &mut runtime::Context, p: u32, size: u32, byte: u8) {
    for i in sample(size) {
        ctx.memory.write::<u8>(p + i, byte);
    }
}

fn filled(ctx: &mut runtime::Context, p: u32, size: u32, byte: u8) -> bool {
    sample(size).all(|i| ctx.memory.read::<u8>(p + i) == byte)
}

/// A new block joins the live ones: 8-byte aligned, of the size asked, apart from every other.
fn note(ctx: &mut runtime::Context, heap: HANDLE, live: &mut Live, p: u32, size: u32, byte: u8) {
    assert_ne!(p, 0, "an allocation of {size:#x} bytes failed");
    assert_eq!(p % 8, 0, "{p:#x} is 8-byte aligned");
    assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), size);
    assert!(!live.contains_key(&p), "{p:#x} was handed out twice");
    if let Some((&q, &(n, _))) = live.range(..p).next_back() {
        assert!(q + n <= p, "{p:#x} is inside the block at {q:#x} (+{n:#x})");
    }
    if let Some((&q, _)) = live.range(p..).next() {
        assert!(p + size <= q, "{p:#x} (+{size:#x}) runs into {q:#x}");
    }
    fill(ctx, p, size, byte);
    live.insert(p, (size, byte));
}

fn alloc(ctx: &mut runtime::Context, heap: HANDLE, live: &mut Live, rng: &mut Rng) -> u32 {
    let size = rng.size();
    let byte = rng.next() as u8 | 1;
    let zero = rng.below(4) == 0;
    let flags = if zero {
        HEAP_FLAGS::ZERO_MEMORY
    } else {
        HEAP_FLAGS::empty()
    };
    let p = HeapAlloc(ctx, heap, flags, size);
    if zero && p != 0 {
        assert!(
            (0..size).all(|i| ctx.memory.read::<u8>(p + i) == 0),
            "the HEAP_ZERO_MEMORY block at {p:#x} (+{size:#x}) is zero"
        );
    }
    note(ctx, heap, live, p, size, byte);
    p
}

/// Every live block is still a block of its size with its bytes.
fn check(ctx: &mut runtime::Context, heap: HANDLE, live: &Live) {
    for (&p, &(size, byte)) in live {
        assert!(HeapValidate(ctx, heap, 0, p), "{p:#x} is a live block");
        assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), size);
        assert!(
            filled(ctx, p, size, byte),
            "{p:#x} (+{size:#x}) kept its bytes"
        );
    }
    assert!(HeapValidate(ctx, heap, 0, 0));
}

/// The live block `pick` chooses is freed.
fn free_one(ctx: &mut runtime::Context, heap: HANDLE, live: &mut Live, pick: u32) -> u32 {
    let (&p, &(size, byte)) = live.iter().nth(pick as usize % live.len()).unwrap();
    assert!(
        filled(ctx, p, size, byte),
        "{p:#x} (+{size:#x}) kept its bytes"
    );
    assert!(HeapFree(ctx, heap, 0, Ptr::new(p)), "HeapFree({p:#x})");
    live.remove(&p);
    p
}

/// `count` blocks, then every other one of them freed: free ranges between live blocks. The
/// freed ones, each with 0xa5 through all of it (no bytes of it read as a block's header).
fn fragment(
    ctx: &mut runtime::Context,
    heap: HANDLE,
    live: &mut Live,
    rng: &mut Rng,
    count: u32,
) -> Vec<(u32, u32)> {
    let blocks: Vec<u32> = (0..count).map(|_| alloc(ctx, heap, live, rng)).collect();
    let mut freed = Vec::new();
    for p in blocks.iter().copied().step_by(2) {
        let (size, byte) = live.remove(&p).unwrap();
        assert!(filled(ctx, p, size, byte));
        for i in 0..size {
            ctx.memory.write::<u8>(p + i, 0xa5);
        }
        assert!(HeapFree(ctx, heap, 0, Ptr::new(p)), "HeapFree({p:#x})");
        freed.push((p, size));
    }
    freed
}

/// HeapWalk from the start: (lpData, cbData, wFlags) of each entry, and the last error once it
/// stops.
fn walk(ctx: &mut runtime::Context, heap: HANDLE) -> (Vec<(u32, u32, u32)>, u32) {
    for i in 0..7 {
        ctx.memory.write::<u32>(ENTRY + 4 * i, 0);
    }
    set_last_error(KEPT);
    let mut out = Vec::new();
    while HeapWalk(ctx, heap, ENTRY) {
        let w = |i: u32| ctx.memory.read::<u32>(ENTRY + 4 * i);
        out.push((w(0), w(1), w(2) >> 16));
        assert!(out.len() < 1_000_000, "the walk doesn't end");
    }
    (out, last_error())
}

/// The walk lists the live blocks, each once with its size, and nothing else as busy; from one
/// region entry to the next the entries go up by address and don't overlap.
fn check_walk(ctx: &mut runtime::Context, heap: HANDLE, live: &Live) {
    let (entries, error) = walk(ctx, heap);
    assert_eq!(error, ERROR_NO_MORE_ITEMS);
    let mut busy = Live::new();
    let mut end = 0;
    for &(data, size, flags) in &entries {
        if flags & REGION != 0 {
            end = 0;
            continue;
        }
        // (But for blocks of the size Windows gives a region of their own.)
        if size < LARGE {
            assert!(
                data >= end,
                "the entry at {data:#x} starts before the one before it ends ({end:#x})"
            );
            end = data + size;
        }
        if flags & BUSY != 0 {
            assert!(busy.insert(data, (size, 0)).is_none(), "{data:#x} twice");
        } else if flags & UNCOMMITTED == 0 {
            // A free block is no live block's memory.
            let before = live.range(..data + size).next_back();
            assert!(
                before.is_none_or(|(&p, &(n, _))| p + n <= data),
                "the free entry at {data:#x} (+{size:#x}) covers a live block"
            );
        }
    }
    let sizes = |m: &Live| m.iter().map(|(&p, &(n, _))| (p, n)).collect::<Vec<_>>();
    assert_eq!(sizes(&busy), sizes(live));
}

fn in_heap<R>(heap: HANDLE, f: impl FnOnce(&crate::heap::Heap) -> R) -> R {
    f(lock().heap(heap).unwrap())
}

/// Thousands of free ranges between live blocks, over grown segments (with HEAP_NO_SERIALIZE,
/// as a single-threaded C runtime creates its heap, and without): allocations of every size
/// after that, reallocations and frees in any order leave each live block apart from the
/// others, of its size, with its bytes; the walk lists exactly the live blocks; and once all
/// are freed, memory of the heap's can be allocated again.
#[test]
fn blocks_stay_apart_among_thousands_of_free_ranges() {
    in_own_process(
        concat!(
            module_path!(),
            "::blocks_stay_apart_among_thousands_of_free_ranges"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for options in [NO_SERIALIZE, 0] {
                let heap = HeapCreate(ctx, options, 0, 0);
                assert_ne!(heap, 0);
                let mut rng = Rng(0x2545_f491_4f6c_dd1d + u64::from(options));
                let mut live = Live::new();
                fragment(ctx, heap, &mut live, &mut rng, 6000);
                check(ctx, heap, &live);
                if options == NO_SERIALIZE {
                    // (What the test is about: without it, it would test little.)
                    assert!(in_heap(heap, |h| h.free_range_count()) >= 1000);
                }
                assert!(in_heap(heap, |h| h.segments().len()) >= 3);
                check_walk(ctx, heap, &live);

                // Allocations, frees and reallocations mixed: the free ranges are taken, split,
                // joined and extended.
                for step in 0..12_000u32 {
                    match rng.below(10) {
                        0..=3 => {
                            alloc(ctx, heap, &mut live, &mut rng);
                        }
                        4..=7 => {
                            let pick = rng.next();
                            free_one(ctx, heap, &mut live, pick);
                        }
                        _ => {
                            let pick = rng.next() as usize % live.len();
                            let (&p, &(old, byte)) = live.iter().nth(pick).unwrap();
                            let size = match rng.below(3) {
                                0 => rng.below(old + 1),
                                1 => old + rng.below(64),
                                _ => old + rng.below(4000),
                            };
                            let q = HeapReAlloc(ctx, heap, HEAP_FLAGS::empty(), Ptr::new(p), size);
                            assert_ne!(q, 0);
                            // (Of the bytes that were written: `sample`.)
                            assert!(
                                sample(old)
                                    .filter(|&i| i < size)
                                    .all(|i| ctx.memory.read::<u8>(q + i) == byte),
                                "{q:#x} (from {p:#x}, {old:#x} to {size:#x} bytes) kept its bytes"
                            );
                            live.remove(&p);
                            note(ctx, heap, &mut live, q, size, byte);
                        }
                    }
                    if step % 3000 == 0 {
                        check(ctx, heap, &live);
                    }
                }
                check(ctx, heap, &live);
                check_walk(ctx, heap, &live);

                // Everything freed, in no order: the walk has no busy block left, and blocks of
                // every size are there to allocate again.
                while !live.is_empty() {
                    let pick = rng.next();
                    let p = free_one(ctx, heap, &mut live, pick);
                    assert!(!HeapValidate(ctx, heap, 0, p));
                }
                check(ctx, heap, &live);
                check_walk(ctx, heap, &live);
                for _ in 0..2000 {
                    alloc(ctx, heap, &mut live, &mut rng);
                }
                check(ctx, heap, &live);
                check_walk(ctx, heap, &live);
                assert!(HeapDestroy(ctx, heap));
            }
        },
    );
}

/// A freed block is refused whether its memory joined a free range or waits in a bin, and so is
/// an address inside its memory: HeapFree FALSE with ERROR_INVALID_PARAMETER, HeapSize ~0
/// with the same, HeapValidate FALSE with the last error kept. Nothing changes for the live
/// blocks around them, and the next allocations are still apart from all of them.
// Wine: dlls/ntdll/heap.c RtlFreeHeap, RtlSizeHeap (unsafe_block_from_ptr: a freed block and a
// pointer that is no block's are STATUS_INVALID_PARAMETER); RtlValidateHeap sets no last error.
#[test]
fn freed_blocks_among_free_ranges_are_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::freed_blocks_among_free_ranges_are_refused"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for options in [NO_SERIALIZE, 0] {
                let heap = HeapCreate(ctx, options, 0, 0);
                let mut rng = Rng(0x9e37_79b9_7f4a_7c15 + u64::from(options));
                let mut live = Live::new();
                let freed = fragment(ctx, heap, &mut live, &mut rng, 5000);
                for &(p, size) in &freed {
                    // (Past a small block's end is the next block, which may be live.)
                    for q in [p, p + 8, p + 16]
                        .into_iter()
                        .filter(|&q| q == p || q < p + size)
                    {
                        set_last_error(KEPT);
                        assert!(!HeapValidate(ctx, heap, 0, q), "HeapValidate({q:#x})");
                        assert_eq!(last_error(), KEPT);
                        assert!(!HeapFree(ctx, heap, 0, Ptr::new(q)), "HeapFree({q:#x})");
                        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
                        set_last_error(KEPT);
                        assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(q)), u32::MAX);
                        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
                    }
                }
                check(ctx, heap, &live);
                check_walk(ctx, heap, &live);
                for _ in 0..3000 {
                    alloc(ctx, heap, &mut live, &mut rng);
                }
                check(ctx, heap, &live);
                check_walk(ctx, heap, &live);
                assert!(HeapDestroy(ctx, heap));
            }
        },
    );
}

/// Guest threads in parallel (THESEUS_THREADS=parallel) allocating from and freeing to one
/// heap: each thread's blocks keep the bytes it wrote outside the lock, no two threads get
/// overlapping blocks, and the walk at the end lists exactly the blocks still live.
#[test]
fn parallel_threads_share_a_fragmented_heap() {
    in_own_process(
        concat!(module_path!(), "::parallel_threads_share_a_fragmented_heap"),
        || {
            // SAFETY: in its own process, before anything reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            // This thread holds the winapi lock, as a program's first thread does at load.
            crate::gil::install();
            assert!(crate::gil::parallel());
            let mut ctx = setup();
            let ctx = &mut ctx;
            for options in [NO_SERIALIZE, 0] {
                let heap = HeapCreate(ctx, options, 0, 0);
                let mut rng = Rng(0xd1b5_4a32_d192_ed03 + u64::from(options));
                let mut live = Live::new();
                fragment(ctx, heap, &mut live, &mut rng, 3000);
                let threads: Vec<_> = (0..4u64)
                    .map(|t| {
                        let _ = crate::gil::thread_created();
                        let memory = ctx.memory.unsafe_clone();
                        std::thread::spawn(move || {
                            let mut ctx = crate::test_util::context();
                            ctx.memory = memory;
                            let ctx = &mut ctx;
                            let mut rng = Rng(0x1234_5678_9abc_def1 + t);
                            let mut mine: Vec<(u32, u32, u8)> = Vec::new();
                            for _ in 0..6000 {
                                if mine.is_empty() || rng.below(100) < 55 {
                                    let size = rng.size().min(20_000);
                                    let byte = rng.next() as u8 | 1;
                                    // Each call under the winapi lock, as a builtin's wrapper
                                    // takes it; the block's bytes are written outside it, as
                                    // guest code runs.
                                    let held = crate::gil::enter("HeapAlloc");
                                    let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), size);
                                    drop(held);
                                    assert_ne!(p, 0);
                                    fill(ctx, p, size, byte);
                                    mine.push((p, size, byte));
                                } else {
                                    let i = rng.next() as usize % mine.len();
                                    // (Remove entry `i`, the last one taking its place.)
                                    let Some(&(p, size, byte)) = mine.get(i) else {
                                        continue;
                                    };
                                    if let Some(last) = mine.pop()
                                        && let Some(slot) = mine.get_mut(i)
                                    {
                                        *slot = last;
                                    }
                                    assert!(filled(ctx, p, size, byte), "{p:#x} kept its bytes");
                                    let held = crate::gil::enter("HeapFree");
                                    assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), size);
                                    assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
                                    drop(held);
                                }
                            }
                            mine
                        })
                    })
                    .collect();
                // (The lock let go while the threads run, as a blocking call does.)
                let all: Vec<_> =
                    crate::gil::blocking(|| threads.into_iter().map(|t| t.join()).collect());
                for mine in all {
                    for (p, size, byte) in mine.expect("a thread's checks passed") {
                        assert!(filled(ctx, p, size, byte), "{p:#x} kept its bytes");
                        // (Apart from every other thread's blocks and the first thread's.)
                        note(ctx, heap, &mut live, p, size, byte);
                    }
                }
                check(ctx, heap, &live);
                check_walk(ctx, heap, &live);
                assert!(HeapDestroy(ctx, heap));
            }
        },
    );
}
