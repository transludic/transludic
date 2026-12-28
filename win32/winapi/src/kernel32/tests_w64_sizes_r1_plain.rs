//! The calls of tests_w64_sizes_r1 with sizes that fit in 32 bits, in both widths: a size longer
//! than the section or the allocation, and MEM_RELEASE with a size. Every check names its row of
//! testdata/sizes_plain.wine.txt (sizes_plain.w64.wine.txt has the same rows).

use super::*;
use crate::HANDLE;
use crate::heap::Heap;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const UNTOUCHED: u32 = 0xdead_beef;
const OUT: u32 = 0x4000;
const THIS_PROCESS: u32 = u32::MAX;
const DECOMMIT: u32 = 0x4000;
const RELEASE: u32 = 0x8000;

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

fn section(ctx: &mut Context) -> HANDLE {
    let h = CreateFileMappingA(ctx, HANDLE::from_raw(u32::MAX), 0, 4, 0, 0x2000, 0);
    assert_ne!(h.to_raw(), 0);
    h
}

fn check(rows: &[(&str, (u32, u32), (u32, u32))]) {
    let wrong: Vec<String> = rows
        .iter()
        .filter(|(_, got, recorded)| got != recorded)
        .map(|(name, got, recorded)| format!("{name}: got {got:x?}, recorded {recorded:x?}"))
        .collect();
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// (whether the view was made, last error)
fn map(ctx: &mut Context, h: HANDLE, offset: u32, size: u32) -> (u32, u32) {
    SetLastError(ctx, UNTOUCHED);
    let view = MapViewOfFile(ctx, h, 2, 0, offset, size);
    (u32::from(view != 0), GetLastError(ctx))
}

#[test]
fn views() {
    in_own_process(concat!(module_path!(), "::views"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let h = section(ctx);
        let bad = map(ctx, HANDLE::from_raw(0x1234), 0, 0x1000);
        let offset = map(ctx, h, 0x100, 0x1000);
        let long = map(ctx, h, 0, 0x10000);
        check(&[
            ("MapViewOfFile of a bad handle of 0x1000", bad, (0, 6)),
            ("MapViewOfFile at offset 0x100 of 0x1000", offset, (0, 1132)),
            ("MapViewOfFile of 0x10000", long, (0, 5)),
        ]);
    });
}

#[test]
fn section_views() {
    in_own_process(concat!(module_path!(), "::section_views"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let h = section(ctx);
        let mut status = |size: u32| {
            ctx.memory.write::<u64>(OUT, 0);
            ctx.memory.write::<u64>(OUT + 8, u64::from(size));
            let this = HANDLE::from_raw(THIS_PROCESS);
            let f = crate::ntdll::NtMapViewOfSection;
            (f(ctx, h, this, OUT, 0, 0, 0, OUT + 8, 1, 0, 4), 0)
        };
        let (fits, long) = (status(0x2000), status(0x10000));
        check(&[
            ("NtMapViewOfSection of 0x2000", fits, (0, 0)),
            ("NtMapViewOfSection of 0x10000", long, (0xc000_001f, 0)),
        ]);
    });
}

#[test]
fn freeing() {
    in_own_process(concat!(module_path!(), "::freeing"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let block = |ctx: &mut Context| {
            let p = VirtualAlloc(ctx, crate::Ptr::new(0), 0x3000, 0x3000, 4);
            assert_ne!(p, 0);
            p
        };
        let p = block(ctx);
        SetLastError(ctx, UNTOUCHED);
        let freed = VirtualFree(ctx, crate::Ptr::new(p), 0x3000, RELEASE);
        let release = (u32::from(freed), GetLastError(ctx));
        let mut nt = |kind: u32| {
            let p = block(ctx);
            ctx.memory.write::<u64>(OUT, u64::from(p));
            ctx.memory.write::<u64>(OUT + 8, 0x10_0000);
            let f = crate::ntdll::NtFreeVirtualMemory;
            (
                f(ctx, HANDLE::from_raw(THIS_PROCESS), OUT, OUT + 8, kind),
                0,
            )
        };
        let (decommit_long, release_long) = (nt(DECOMMIT), nt(RELEASE));
        check(&[
            ("VirtualFree release of 0x3000", release, (0, 87)),
            (
                "NtFreeVirtualMemory decommit of 0x100000",
                decommit_long,
                (0xc000_001a, 0),
            ),
            (
                "NtFreeVirtualMemory release of 0x100000",
                release_long,
                (0xc000_001a, 0),
            ),
        ]);
    });
}
