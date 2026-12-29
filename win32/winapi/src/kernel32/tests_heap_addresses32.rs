// SPDX-License-Identifier: Apache-2.0
//! A 32-bit program's blocks are where they were before heaps learned a second alignment
//! (issue 3709): the addresses of a fixed series of calls, relative to their heap or segment.
//! The values are this allocator's placement, worked out by hand from the 8-byte layout (a 4-byte
//! header, then the data; exact-size bins; else the lowest free range that fits), not Windows'
//! addresses. The test uses nothing newer than that layout, so it runs on the code before too.
// provenance: clean

use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};

/// The process heap of this test: a fixed range.
const BASE: u32 = 0x20_0000;
const BASE_SIZE: u32 = 0x40_0000;

#[test]
fn a_32_bit_program_keeps_its_addresses() {
    let name = concat!(module_path!(), "::a_32_bit_program_keeps_its_addresses");
    in_own_process(name, || {
        let mut ctx = context_with(0x800_0000);
        let ctx = &mut ctx;
        init_state(0x40_0000, 0..0);
        {
            let mut m = mappings();
            m.set_limit(0x800_0000);
            assert!(m.reserve_at("null".into(), 0, 0x10000));
            assert!(m.reserve_at("process heap".into(), BASE, BASE_SIZE));
        }
        lock().process_heap = crate::heap::Heap::new(BASE, BASE_SIZE);
        let heap = GetProcessHeap(ctx);
        let none = HEAP_FLAGS::empty;

        let mut got: Vec<(&str, u32)> = Vec::new();
        let mut note = |what, p: u32| got.push((what, p.wrapping_sub(BASE)));
        let a = HeapAlloc(ctx, heap, none(), 0);
        note("a: 0", a);
        note("b: 1", HeapAlloc(ctx, heap, none(), 1));
        let c = HeapAlloc(ctx, heap, none(), 5);
        note("c: 5", c);
        let d = HeapAlloc(ctx, heap, none(), 24);
        note("d: 24", d);
        let e = HeapAlloc(ctx, heap, none(), 100);
        note("e: 100", e);
        let f = HeapAlloc(ctx, heap, none(), 0x1000);
        note("f: 0x1000", f);
        note("g: 16", HeapAlloc(ctx, heap, none(), 16));
        assert!(HeapFree(ctx, heap, 0, Ptr::new(c)));
        assert!(HeapFree(ctx, heap, 0, Ptr::new(e)));
        note("h: 4", HeapAlloc(ctx, heap, none(), 4));
        note("i: 8, c's place", HeapAlloc(ctx, heap, none(), 8));
        note("j: 99, e's place", HeapAlloc(ctx, heap, none(), 99));
        note(
            "k: d grown",
            HeapReAlloc(ctx, heap, none(), Ptr::new(d), 200),
        );
        note("f shrunk", HeapReAlloc(ctx, heap, none(), Ptr::new(f), 16));
        note("l: f's tail", HeapAlloc(ctx, heap, none(), 4076));
        note("m: 30", HeapAlloc(ctx, heap, none(), 30));
        note("n: 24, d's place", HeapAlloc(ctx, heap, none(), 24));
        note("o: LocalAlloc 20", LocalAlloc(ctx, 0, 20));
        note("p: GlobalAlloc 33", GlobalAlloc(ctx, GMEM::empty(), 33));
        note("q: 0x3000", HeapAlloc(ctx, heap, none(), 0x3000));
        let r = HeapAlloc(ctx, heap, none(), 0x80000);
        note("r: a large block", r);
        note(
            "s: r grown",
            HeapReAlloc(ctx, heap, none(), Ptr::new(r), 0x80100),
        );
        let t = HeapAlloc(ctx, heap, none(), 0x5000);
        note("t: 0x5000", t);
        let in_place = HEAP_FLAGS::REALLOC_IN_PLACE_ONLY;
        note(
            "t grown in place",
            HeapReAlloc(ctx, heap, in_place, Ptr::new(t), 0x5100),
        );
        note("u: 0x5000", HeapAlloc(ctx, heap, none(), 0x5000));
        assert!(HeapFree(ctx, heap, 0, Ptr::new(a)));
        note("v: 0, a's place", HeapAlloc(ctx, heap, none(), 0));
        assert_eq!(
            got,
            [
                ("a: 0", 0x8),
                ("b: 1", 0x10),
                ("c: 5", 0x18),
                ("d: 24", 0x28),
                ("e: 100", 0x48),
                ("f: 0x1000", 0xb0),
                ("g: 16", 0x10b8),
                ("h: 4", 0x10d0),
                ("i: 8, c's place", 0x18),
                ("j: 99, e's place", 0x48),
                ("k: d grown", 0x10d8),
                ("f shrunk", 0xb0),
                ("l: f's tail", 0xc8),
                ("m: 30", 0x11a8),
                ("n: 24, d's place", 0x28),
                ("o: LocalAlloc 20", 0x11d0),
                ("p: GlobalAlloc 33", 0x11e8),
                ("q: 0x3000", 0x1210),
                ("r: a large block", 0x4220),
                ("s: r grown", 0x8_4260),
                ("t: 0x5000", 0x4218),
                ("t grown in place", 0x4218),
                ("u: 0x5000", 0x9320),
                ("v: 0, a's place", 0x8),
            ]
        );

        // HeapCreate's heap, relative to its handle: the first header at 0x484.
        let h = HeapCreate(ctx, 0, 0, 0);
        assert_ne!(h, 0);
        let at = |p: u32| p.wrapping_sub(h);
        let a = HeapAlloc(ctx, h, none(), 10);
        assert_eq!(at(a), 0x488);
        assert_eq!(at(HeapAlloc(ctx, h, none(), 100)), 0x498);
        assert_eq!(at(HeapReAlloc(ctx, h, none(), Ptr::new(a), 40)), 0x500);
        assert_eq!(at(HeapAlloc(ctx, h, none(), 8)), 0x488);
        // Blocks in a segment added later, relative to it: a block, then a large one.
        let e = HeapAlloc(ctx, h, none(), 0x10000);
        let g = HeapAlloc(ctx, h, none(), 0x80000);
        let segments = lock().heap(h).map_or_else(Vec::new, |heap| heap.segments());
        assert_eq!(segments.len(), 2);
        let second = segments[1].0.start;
        assert_eq!(e.wrapping_sub(second), 0x8);
        assert_eq!(g.wrapping_sub(second), 0x1_0020);
    });
}
