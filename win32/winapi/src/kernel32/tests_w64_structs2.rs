//! A 64-bit program's thread attribute list, heap walk entries and C runtime block of
//! inherited descriptors (ticket 3584). Recordings: testdata/heap_info64.w64.wine.txt and
//! testdata/once_and_fds.w64.wine.txt. Upper halves that a 32-bit value leaves undefined are
//! poisoned.

use super::*;
use crate::test_util::{call_win64, context, in_own_process};

/// An upper half no callee may look at.
const P: u64 = 0x7777_7777_0000_0000;
const SIZE: u32 = 0x2000;
const LIST: u32 = 0x2100;
const VALUE: u32 = 0x2200;

fn error(ctx: &mut runtime::Context) -> u32 {
    GetLastError(ctx)
}

#[test]
fn attribute_list() {
    in_own_process(concat!(module_path!(), "::attribute_list"), || {
        let mut ctx = context();
        let init = InitializeProcThreadAttributeList_win64;
        // Rows "attribute list of 1/2/3: 0 122, 48/72/96 bytes".
        for (count, bytes) in [(1u64, 48u64), (2, 72), (3, 96)] {
            ctx.memory.write::<u64>(SIZE, 0);
            SetLastError(&mut ctx, 0xdead_beef);
            let args = [0, P | count, P, SIZE.into()];
            assert_eq!(call_win64(&mut ctx, init, &args) as u32, 0);
            assert_eq!(error(&mut ctx), 122);
            assert_eq!(ctx.memory.read::<u64>(SIZE), bytes);
        }
        // Rows "one byte short: 0 122, 96 bytes" and "enough: 1".
        let args = [LIST.into(), P | 3, P, SIZE.into()];
        ctx.memory.write::<u64>(SIZE, 95);
        assert_eq!(call_win64(&mut ctx, init, &args) as u32, 0);
        assert_eq!(error(&mut ctx), 122);
        assert_eq!(ctx.memory.read::<u64>(SIZE), 96);
        assert!(crate::guest::fill(&mut ctx.memory, LIST, 104, 0xcc));
        assert_eq!(call_win64(&mut ctx, init, &args) as u32, 1);
        // mask, size, count; pad is left alone; unk is 8 bytes.
        assert_eq!(ctx.memory.read::<u32>(LIST), 0);
        assert_eq!(ctx.memory.read::<u32>(LIST + 4), 3);
        assert_eq!(ctx.memory.read::<u32>(LIST + 8), 0);
        assert_eq!(ctx.memory.read::<u32>(LIST + 12), 0xcccc_cccc);
        assert_eq!(ctx.memory.read::<u64>(LIST + 16), 0);

        // The rows of the calls in their order: (attribute, size, returned, last error).
        let update = UpdateProcThreadAttribute_win64;
        for (attribute, size, returned, last) in [
            (0x2_0000u32, 4u64, 0, 24), // "parent process, size 4: 0 24"
            (0x2_0000, 8, 1, 0xdead_beef),
            (0x2_0000, 16, 0, 24),
            (0x2_0002, 0, 1, 0xdead_beef), // "handle list, size 0: 1"
            (0x2_0002, 4, 0, 24),
            (0x2_0002, 12, 0, 24),
            (0x2_0002, 16, 0, 698),
            (0x2_0007, 4, 1, 0xdead_beef), // "mitigation, size 4: 1"
            (0x2_0007, 8, 0, 31),
            (0x2_000b, 4, 0, 31), // "protection, size 4: 0 31"
            (0x2_000b, 8, 0, 31),
        ] {
            SetLastError(&mut ctx, 0xdead_beef);
            let args = [
                LIST.into(),
                P,
                attribute.into(),
                P | u64::from(VALUE),
                size,
                0,
                0,
            ];
            let got = (call_win64(&mut ctx, update, &args) as u32, error(&mut ctx));
            assert_eq!(got, (returned, last), "{attribute:#x} of {size} bytes");
        }
        // Three entries of { DWORD_PTR attr, SIZE_T size, void *value } from +24.
        assert_eq!(ctx.memory.read::<u32>(LIST + 8), 3);
        for (i, (attribute, size)) in [(0x2_0000u64, 8u64), (0x2_0002, 0), (0x2_0007, 4)]
            .into_iter()
            .enumerate()
        {
            let at = LIST + 24 + 24 * i as u32;
            assert_eq!(ctx.memory.read::<u64>(at), attribute, "entry {i}");
            assert_eq!(ctx.memory.read::<u64>(at + 8), size, "entry {i}");
            assert_eq!(
                ctx.memory.read::<u64>(at + 16),
                u64::from(VALUE),
                "entry {i}"
            );
        }
        assert_eq!(ctx.memory.read::<u32>(LIST + 96), 0xcccc_cccc);
    });
}

#[test]
fn rtl_walk_heap_entry() {
    in_own_process(concat!(module_path!(), "::rtl_walk_heap_entry"), || {
        let mut ctx = context();
        ctx.memory = runtime::Memory::leak_new(0x40_0000);
        init_state(0x40_0000, 0..0);
        {
            let mut m = mappings();
            m.set_limit(0x40_0000);
            assert!(m.reserve_at("null".into(), 0, 0x10000));
        }
        let heap = HeapCreate(&mut ctx, 0, 0, 0);
        let a = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 100);
        let b = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 33);
        assert!(a != 0 && b != 0);
        let entry = 0x2100u32;
        assert!(crate::guest::fill(&mut ctx.memory, entry, 64, 0));
        ctx.cpu.long_mode = true;
        let args = [P | u64::from(heap), entry.into()];
        let (mut seen, mut steps) = (0, 0);
        let status = loop {
            let status = call_win64(&mut ctx, crate::ntdll::RtlWalkHeap_win64, &args) as u32;
            steps += 1;
            if status != 0 || steps > 50 {
                break status;
            }
            let data = ctx.memory.read::<u64>(entry);
            for (block, size) in [(a, 100u64), (b, 33)] {
                if data == u64::from(block) {
                    seen += 1;
                    // "RtlWalkHeap 100-byte block after the address: 64000000 00000000
                    // 0c001140 00000000 ..." (the overhead byte is the heap's own).
                    assert_eq!(ctx.memory.read::<u64>(entry + 8), size);
                    assert_eq!(ctx.memory.read::<u8>(entry + 17), 0, "region");
                    assert_eq!(ctx.memory.read::<u16>(entry + 18), 0x4011);
                }
            }
        };
        assert_eq!(seen, 2);
        // "RtlWalkHeap ends with 0x8000001a"
        assert_eq!(status, 0x8000_001a);

        // "PROCESS_HEAP_ENTRY: 40 bytes, cbData 8, cbOverhead 12, iRegionIndex 13, wFlags
        // 14", "HeapWalk block of 100 bytes, flags 0x4" and "HeapWalk ends with 259".
        assert!(crate::guest::fill(&mut ctx.memory, entry, 40, 0));
        let (mut seen, mut steps) = (0, 0);
        while call_win64(&mut ctx, HeapWalk_win64, &args) as u32 == 1 && steps < 50 {
            steps += 1;
            let data = ctx.memory.read::<u64>(entry);
            for (block, size) in [(a, 100u32), (b, 33)] {
                if data == u64::from(block) {
                    seen += 1;
                    assert_eq!(ctx.memory.read::<u32>(entry + 8), size);
                    assert_eq!(ctx.memory.read::<u16>(entry + 14), 4);
                }
            }
        }
        assert_eq!(seen, 2);
        assert_eq!(error(&mut ctx), 259);
    });
}

/// The block a 64-bit program's C runtime gets: "child: 6 descriptors, block of 58 bytes, 9 per
/// descriptor", "fd 4 flags 0, handle -1". It reaches the child as it is, and a count that the
/// block can't hold doesn't panic.
#[test]
fn inherited_descriptor_block() {
    in_own_process(
        concat!(module_path!(), "::inherited_descriptor_block"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            ctx.cpu.long_mode = true;
            let mut block = 6u32.to_le_bytes().to_vec();
            block.extend([0x41, 0x41, 0x41, 0x01, 0x00, 0xa1]);
            for handle in [
                u64::MAX - 1,
                u64::MAX - 1,
                u64::MAX - 1,
                0x1230,
                u64::MAX,
                0x1240,
            ] {
                block.extend(handle.to_le_bytes());
            }
            assert_eq!(block.len(), 58);
            let (cb, at) = super::startinfo_block::adopt(&mut ctx, &block);
            assert_eq!(cb, 58);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, at, 58),
                Some(block.as_slice())
            );
            for count in [7u32, 0x1000, u32::MAX] {
                let mut long = block.clone();
                long.splice(0..4, count.to_le_bytes());
                let (cb, at) = super::startinfo_block::adopt(&mut ctx, &long);
                assert_eq!(cb, 58, "count {count:#x}");
                assert_eq!(
                    crate::guest::bytes(&ctx.memory, at, 58),
                    Some(long.as_slice())
                );
            }
        },
    );
}
