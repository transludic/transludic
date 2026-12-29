//! A 64-bit program's SIZE_T arguments are whole (ticket 3594): a size no guest block can hold
//! is refused as 64-bit Wine refuses it, never cut to its low half. Each check names its row of
//! testdata/huge_sizes.w64.wine.txt ("huge" is 0x7fffffffffff0000 there, "max" all ones; CUT is
//! a size whose low half is small). Upper halves a 32-bit value leaves undefined are poisoned.

use super::*;
use crate::heap::Heap;
use crate::test_util::{call_win64, context_with, in_own_process};
use runtime::{Cont, Context};

const P: u64 = 0x7777_7777_0000_0000;
const HUGE: u64 = 0x7fff_ffff_ffff_0000;
const MAX: u64 = u64::MAX;
const CUT: u64 = 0x1_0000_0010;
const SIZES: [u64; 4] = [HUGE, MAX, CUT, 0x1_0000_0000];
const UNTOUCHED: u32 = 0xdead_beef;
const OUT: u32 = 0x4000;
const BUF: u32 = 0x4100;

fn process() -> Context {
    const SIZE: usize = 0x800_0000;
    let ctx = context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    crate::kernel32::lock().process_heap = Heap::new(0x20_0000, 0x4_0000);
    ctx
}

/// The call's result, and the last error it leaves over UNTOUCHED.
fn call(ctx: &mut Context, f: fn(&mut Context) -> Cont, args: &[u64]) -> (u64, u32) {
    SetLastError(ctx, UNTOUCHED);
    let result = call_win64(ctx, f, args);
    (result, GetLastError(ctx))
}

/// Rows "HeapAlloc ...", "HeapReAlloc ...", "the block's size after it: 16", "LocalAlloc ...",
/// "GlobalAlloc ...", "GlobalReAlloc ...", "its size after it: 16".
#[test]
fn heap_functions() {
    in_own_process(concat!(module_path!(), "::heap_functions"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let heap = u64::from(crate::kernel32::lock().process_heap.addr);
        let (block, _) = call(ctx, HeapAlloc_win64, &[heap, P, 16]);
        assert_ne!(block, 0);
        let (global, _) = call(ctx, GlobalAlloc_win64, &[P | 2, 16]); // GMEM_MOVEABLE
        assert_ne!(global, 0);
        for size in SIZES {
            for flags in [0u64, 8] {
                let r = call(ctx, HeapAlloc_win64, &[heap, P | flags, size]);
                assert_eq!(r, (0, 8), "HeapAlloc {size:#x}");
            }
            for flags in [0u64, 0x10] {
                let args = [heap, P | flags, block, size];
                let r = call(ctx, HeapReAlloc_win64, &args);
                assert_eq!(r, (0, 8), "HeapReAlloc {flags:#x} {size:#x}");
            }
            for flags in [0u64, 2] {
                let r = call(ctx, LocalAlloc_win64, &[P | flags, size]);
                assert_eq!(r, (0, 8), "LocalAlloc {flags} {size:#x}");
                let r = call(ctx, GlobalAlloc_win64, &[P | flags, size]);
                assert_eq!(r, (0, 8), "GlobalAlloc {flags} {size:#x}");
            }
            let r = call(ctx, GlobalReAlloc_win64, &[global, size, P | 2]);
            assert_eq!(r, (0, 8), "GlobalReAlloc {size:#x}");
            assert_eq!(HeapSize_of(ctx, heap, block), 16);
            assert_eq!(call(ctx, GlobalSize_win64, &[global]).0, 16);
        }
    });
}

#[allow(non_snake_case)]
fn HeapSize_of(ctx: &mut Context, heap: u64, block: u64) -> u64 {
    call(ctx, HeapSize_win64, &[heap, P, block]).0
}

/// Rows "HeapCreate initial huge: not 0", "maximum huge", "initial max", "maximum max".
#[test]
fn heap_create() {
    in_own_process(concat!(module_path!(), "::heap_create"), || {
        let mut ctx = process();
        for size in [HUGE, MAX, CUT] {
            for (initial, maximum) in [(size, 0), (0x1000, size)] {
                let r = call(&mut ctx, HeapCreate_win64, &[P, initial, maximum]);
                assert_ne!(r.0, 0, "{initial:#x} {maximum:#x}");
                assert_eq!(r.1, UNTOUCHED);
            }
        }
    });
}

/// Rows "VirtualAlloc ...", "VirtualProtect ...", "protection after it: 0x4", "VirtualFree
/// decommit ...", "state after it", "VirtualLock ...", "VirtualQuery length ...".
#[test]
fn virtual_functions() {
    in_own_process(concat!(module_path!(), "::virtual_functions"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        for size in SIZES {
            // Within the 64-bit address space it is a lack of memory (sizes_more.w64.wine.txt
            // "reserve of more than is free: 0, last error 8"), past it a bad parameter.
            let error = if size < HUGE { 8 } else { 87 };
            for kind in [0x2000u64, 0x3000] {
                let r = call(ctx, VirtualAlloc_win64, &[0, size, P | kind, P | 4]);
                assert_eq!(r, (0, error), "VirtualAlloc {kind:#x} {size:#x}");
            }
        }
        let (p, _) = call(ctx, VirtualAlloc_win64, &[0, 0x3000, 0x3000, 4]);
        assert_ne!(p, 0);
        // VirtualQuery's answer for p: (State, Protect).
        let query = |ctx: &mut Context| {
            assert_eq!(call(ctx, VirtualQuery_win64, &[p, BUF.into(), 48]).0, 48);
            let state = ctx.memory.read::<u32>(BUF + 32);
            (state, ctx.memory.read::<u32>(BUF + 36))
        };
        for size in [HUGE, CUT] {
            let r = call(ctx, VirtualProtect_win64, &[p, size, P | 2, OUT.into()]);
            assert_eq!(r, (0, 87), "VirtualProtect {size:#x}");
            assert_eq!(query(ctx), (0x1000, 4));
            let r = call(ctx, VirtualFree_win64, &[p, size, P | 0x4000]);
            assert_eq!(r, (0, 87), "VirtualFree {size:#x}");
            assert_eq!(query(ctx).0, 0x1000);
            let r = call(ctx, VirtualLock_win64, &[p, size]);
            assert_eq!(r, (0, 5), "VirtualLock {size:#x}");
        }
        let r = call(ctx, VirtualProtect_win64, &[p, MAX, P | 2, OUT.into()]);
        assert_eq!((r.0 as u32, r.1), (1, UNTOUCHED), "VirtualProtect max");
        assert_eq!(query(ctx), (0x1000, 4));
        let r = call(ctx, VirtualLock_win64, &[p, MAX]);
        assert_eq!((r.0 as u32, r.1), (1, UNTOUCHED), "VirtualLock max");
        for length in [HUGE, MAX, CUT] {
            let r = call(ctx, VirtualQuery_win64, &[p, BUF.into(), length]);
            assert_eq!(r, (48, UNTOUCHED), "VirtualQuery length {length:#x}");
        }
        let r = call(ctx, VirtualFree_win64, &[p, MAX, P | 0x4000]);
        assert_eq!((r.0 as u32, r.1), (1, UNTOUCHED), "VirtualFree max");
        assert_eq!(query(ctx).0, 0x2000);
    });
}

/// Rows "MapViewOfFile huge: 0, last error 5", "max"; "ReadProcessMemory huge: 0, last error
/// 998", "read 0"; "WriteProcessMemory huge: 0, last error 299", "written 0".
#[test]
fn views_and_process_memory() {
    in_own_process(
        concat!(module_path!(), "::views_and_process_memory"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            // INVALID_HANDLE_VALUE, PAGE_READWRITE, 0x2000 bytes.
            let args = [MAX, 0, P | 4, P, P | 0x2000, 0];
            let (mapping, _) = call(ctx, CreateFileMappingA_win64, &args);
            assert_ne!(mapping, 0);
            for size in SIZES {
                let r = call(ctx, MapViewOfFile_win64, &[mapping, P | 2, P, P, size]);
                assert_eq!(r, (0, 5), "MapViewOfFile {size:#x}");
                let r = call(ctx, MapViewOfFileEx_win64, &[mapping, P | 2, P, P, size, 0]);
                assert_eq!(r, (0, 5), "MapViewOfFileEx {size:#x}");
            }
            let (p, _) = call(ctx, VirtualAlloc_win64, &[0, 0x1000, 0x3000, 4]);
            assert_ne!(p, 0);
            for (function, error) in [
                (ReadProcessMemory_win64 as fn(&mut Context) -> Cont, 998),
                (WriteProcessMemory_win64, 299),
            ] {
                ctx.memory.write::<u64>(OUT, 5);
                let args = [MAX, p, BUF.into(), HUGE, OUT.into()];
                assert_eq!(call(ctx, function, &args), (0, error));
                assert_eq!(ctx.memory.read::<u64>(OUT), 0);
            }
        },
    );
}

/// PSIZE_T and PVOID* are 8 bytes (no row: the width of the documented types).
#[test]
fn pointer_sized_outputs() {
    in_own_process(concat!(module_path!(), "::pointer_sized_outputs"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        ctx.memory.write::<u64>(OUT, P);
        ctx.memory.write::<u64>(OUT + 8, P);
        let args = [MAX, OUT.into(), u64::from(OUT) + 8];
        assert_eq!(call(ctx, GetProcessWorkingSetSize_win64, &args).0 as u32, 1);
        assert_eq!(ctx.memory.read::<u64>(OUT), 200 << 10);
        assert_eq!(ctx.memory.read::<u64>(OUT + 8), 1380 << 10);

        let (base, size) = (OUT, OUT + 8);
        ctx.memory.write::<u64>(base, 0);
        ctx.memory.write::<u64>(size, 0x1000);
        let args = [MAX, base.into(), P, size.into(), P | 0x3000, P | 4];
        let status = call(ctx, crate::ntdll::NtAllocateVirtualMemory_win64, &args).0;
        assert_eq!(status as u32, 0);
        assert!(
            ctx.memory.read::<u64>(base) != 0 && ctx.memory.read::<u64>(base) <= u32::MAX.into()
        );
        assert_eq!(ctx.memory.read::<u64>(size), 0x1000);
    });
}
