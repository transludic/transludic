//! Retro-review bugs (deusex-web traces/retro-review/kernel-misc.md): BSTRs that leaked (1121)
//! and allocations that panicked on a full heap where Windows and Wine return NULL or
//! E_OUTOFMEMORY (1120).

use super::*;
use crate::test_util::{context, in_own_process};

/// Issue 1121: SysFreeString gives the BSTR's block back; the heap hands the same block out for
/// the next string of that size (a leak gave a new one each time). NULL is nothing.
#[test]
fn sys_free_string_frees() {
    in_own_process(concat!(module_path!(), "::sys_free_string_frees"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x8000, 0x4000);
        let a = ordinal4(&mut ctx, 0, 8);
        assert_ne!(a, 0);
        ordinal6(&mut ctx, a);
        let b = ordinal4(&mut ctx, 0, 8);
        assert_eq!(b, a, "the freed BSTR's block is reused");
        ordinal6(&mut ctx, 0);
        // A string at a time, 1000 times, in a 16 KB heap: no leak, so no exhaustion.
        ordinal6(&mut ctx, b);
        for _ in 0..1000 {
            let s = ordinal4(&mut ctx, 0, 100);
            assert_ne!(s, 0);
            ordinal6(&mut ctx, s);
        }
    });
}

/// Issue 1120: a heap that can't give the block. SysAllocStringLen is NULL; CopyStgMedium of an
/// HGLOBAL is E_OUTOFMEMORY; SHGetKnownFolderPath is E_OUTOFMEMORY with a NULL path.
#[test]
fn full_heap_is_null_not_a_panic() {
    in_own_process(
        concat!(module_path!(), "::full_heap_is_null_not_a_panic"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x8000, 0x400);
            assert_eq!(ordinal4(&mut ctx, 0, 0x1000), 0);
            // CopyStgMedium: TYMED_HGLOBAL with a 0x800-byte block (GlobalSize) the heap can't copy.
            let block = crate::kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, 0x300)
                .unwrap();
            // Fill the rest, so the heap has nothing left.
            while crate::kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, 8)
                .is_some()
            {}
            let (src, dst) = (0x2000, 0x2010);
            ctx.memory.write::<[u32; 3]>(src, [1, block, 0]);
            assert_eq!(
                crate::urlmon::CopyStgMedium(&mut ctx, src, dst),
                0x8007_000e
            );
            // SHGetKnownFolderPath(FOLDERID_LocalAppData), the heap now full.
            let rfid = 0x2100;
            ctx.memory.write::<[u8; 16]>(
                rfid,
                [
                    0x85, 0x27, 0xb3, 0xf1, 0xba, 0x6f, 0xcf, 0x4f, 0x9d, 0x55, 0x7b, 0x8e, 0x7f,
                    0x15, 0x70, 0x91,
                ],
            );
            let out = 0x2200;
            ctx.memory.write::<u32>(out, 0xdead_beef);
            assert_eq!(
                crate::shell32::SHGetKnownFolderPath(&mut ctx, rfid, 0, 0, out),
                0x8007_000e
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        },
    );
}
