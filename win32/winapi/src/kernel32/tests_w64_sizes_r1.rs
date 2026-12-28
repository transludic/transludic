//! Sizes past 4 GB from a 64-bit program, beyond huge_sizes: calls through a process handle, bad
//! handles and offsets beside the size, memory that isn't committed, sections, pointer checks
//! and the task allocator. Every check names its row of testdata/sizes_more.w64.wine.txt
//! ("huge", "max", "low 16" and "low 0" are the sizes its header gives). Upper halves a 32-bit
//! value leaves undefined are poisoned.

#![cfg(feature = "x64")]

use super::*;
use crate::heap::Heap;
use crate::test_util::{call_win64, context_with, in_own_process};
use runtime::{Cont, Context};

const P: u64 = 0x7777_7777_0000_0000;
const HUGE: u64 = 0x7fff_ffff_ffff_0000;
const MAX: u64 = u64::MAX;
const LOW_16: u64 = 0x7fff_0000_0000_0010;
const LOW_0: u64 = 0x7fff_0000_0000_0000;
const THIS_PROCESS: u64 = u64::MAX;
const NO_HANDLE: u64 = 0x1234;
const UNTOUCHED: u32 = 0xdead_beef;
const OUT: u32 = 0x4000;
const BUF: u32 = 0x4100;
const DECOMMIT: u64 = P | 0x4000;
const RELEASE: u64 = P | 0x8000;
const RESERVE: u64 = P | 0x2000;
const COMMITTED: u32 = 0x1000;
const RESERVED: u32 = 0x2000;

fn process() -> Context {
    const SIZE: usize = 0x800_0000;
    let mut ctx = context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    crate::kernel32::lock().process_heap = Heap::new(0x20_0000, 0x4_0000);
    ctx.cpu.long_mode = true;
    ctx
}

/// The call's result, and the last error it leaves over UNTOUCHED.
fn call(ctx: &mut Context, f: fn(&mut Context) -> Cont, args: &[u64]) -> (u64, u32) {
    SetLastError(ctx, UNTOUCHED);
    let result = call_win64(ctx, f, args);
    (result, GetLastError(ctx))
}

/// The rows that don't agree, all of them at once.
#[derive(Default)]
struct Rows(Vec<String>);

impl Rows {
    fn row<T: PartialEq + std::fmt::Debug>(&mut self, name: &str, got: T, recorded: T) {
        if got != recorded {
            self.0
                .push(format!("{name}: got {got:x?}, recorded {recorded:x?}"));
        }
    }

    fn done(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

/// 0x3000 bytes of VirtualAlloc.
fn block(ctx: &mut Context, kind: u64) -> u64 {
    let (p, _) = call(ctx, VirtualAlloc_win64, &[0, 0x3000, P | kind, P | 4]);
    assert_ne!(p, 0);
    p
}

/// An address VirtualAlloc gave and got back.
fn free_address(ctx: &mut Context) -> u64 {
    let p = block(ctx, 0x3000);
    assert_eq!(call(ctx, VirtualFree_win64, &[p, 0, RELEASE]).0 as u32, 1);
    p
}

/// VirtualQuery's State for `p`.
fn state(ctx: &mut Context, p: u64) -> u32 {
    assert_eq!(
        call(ctx, VirtualQuery_win64, &[p, BUF.into(), 48]).0,
        48,
        "VirtualQuery"
    );
    ctx.memory.read::<u32>(BUF + 32)
}

fn yes_no(r: (u64, u32)) -> (u32, u32) {
    (u32::from(r.0 as u32 != 0), r.1)
}

/// Freeing through a process handle and through ntdll, and with MEM_RELEASE.
#[test]
fn freeing() {
    in_own_process(concat!(module_path!(), "::freeing"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();

        let p = block(ctx, 0x3000);
        let r = call(ctx, VirtualFreeEx_win64, &[THIS_PROCESS, p, MAX, DECOMMIT]);
        rows.row("VirtualFreeEx decommit max", yes_no(r), (1, UNTOUCHED));
        rows.row(
            "VirtualFreeEx decommit max, after it",
            state(ctx, p),
            RESERVED,
        );

        let p = block(ctx, 0x3000);
        let r = call(ctx, VirtualFree_win64, &[p, LOW_16, RELEASE]);
        rows.row("VirtualFree release low 16", yes_no(r), (0, 87));
        rows.row(
            "VirtualFree release low 16, after it",
            state(ctx, p),
            COMMITTED,
        );

        for (name, kind) in [("decommit", DECOMMIT), ("release", RELEASE)] {
            let p = block(ctx, 0x3000);
            ctx.memory.write::<u64>(OUT, p);
            ctx.memory.write::<u64>(OUT + 8, LOW_16);
            let args = [THIS_PROCESS, OUT.into(), u64::from(OUT) + 8, kind];
            let r = call(ctx, crate::ntdll::NtFreeVirtualMemory_win64, &args);
            let name = format!("NtFreeVirtualMemory {name} low 16");
            rows.row(&name, r.0 as u32, 0xc000_001a);
            rows.row(&format!("{name}, after it"), state(ctx, p), COMMITTED);
        }

        let gone = free_address(ctx);
        let r = call(ctx, VirtualFree_win64, &[gone, LOW_16, DECOMMIT]);
        rows.row(
            "VirtualFree decommit of free memory low 16",
            yes_no(r),
            (0, 487),
        );
        rows.done();
    });
}

/// A bad handle, offset or address is reported before the size.
#[test]
fn another_bad_argument() {
    in_own_process(concat!(module_path!(), "::another_bad_argument"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();
        let r = call(
            ctx,
            VirtualAllocEx_win64,
            &[NO_HANDLE, 0, HUGE, RESERVE, P | 4],
        );
        rows.row("VirtualAllocEx of a bad process huge", r, (0, 6));

        let args = [MAX, 0, P | 4, P, P | 0x2000, 0];
        let (mapping, _) = call(ctx, CreateFileMappingA_win64, &args);
        assert_ne!(mapping, 0);
        // The errors are the size's only when nothing else is wrong: the same calls with a size
        // that fits (sizes_plain.w64.wine.txt).
        for size in [0x1000, HUGE] {
            let which = if size == HUGE { "huge" } else { "of 0x1000" };
            let args = [NO_HANDLE, P | 2, P, P, size];
            let r = call(ctx, MapViewOfFile_win64, &args);
            rows.row(&format!("MapViewOfFile of a bad handle {which}"), r, (0, 6));
            let args = [mapping, P | 2, P, P | 0x100, size];
            let r = call(ctx, MapViewOfFile_win64, &args);
            rows.row(
                &format!("MapViewOfFile at offset 0x100 {which}"),
                r,
                (0, 1132),
            );
            let args = [mapping, P | 2, P, P, size, 0x123_0100];
            let r = call(ctx, MapViewOfFileEx_win64, &args);
            rows.row(
                &format!("MapViewOfFileEx at a misaligned address {which}"),
                r,
                (0, 1132),
            );
        }
        rows.done();
    });
}

/// A range that wraps the address space, where nothing is committed.
#[test]
fn protecting_what_is_not_committed() {
    in_own_process(
        concat!(module_path!(), "::protecting_what_is_not_committed"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let mut rows = Rows::default();
            let p = block(ctx, 0x2000);
            let r = call(ctx, VirtualProtect_win64, &[p, MAX, P | 2, OUT.into()]);
            rows.row("VirtualProtect of a reserved page max", yes_no(r), (0, 487));
            let gone = free_address(ctx);
            let r = call(ctx, VirtualProtect_win64, &[gone, MAX, P | 2, OUT.into()]);
            rows.row("VirtualProtect of free memory max", yes_no(r), (0, 87));
            rows.done();
        },
    );
}

/// NtMapViewOfSection of a section of 0x2000 bytes.
#[test]
fn section_views() {
    in_own_process(concat!(module_path!(), "::section_views"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();
        let args = [MAX, 0, P | 4, P, P | 0x2000, 0];
        let (mapping, _) = call(ctx, CreateFileMappingA_win64, &args);
        assert_ne!(mapping, 0);
        for (name, size, status) in [
            ("NtMapViewOfSection of 0x2000", 0x2000, 0),
            ("NtMapViewOfSection huge", HUGE, 0xc000_001f),
            (
                "NtMapViewOfSection of 4 GB + 16",
                0x1_0000_0010,
                0xc000_001fu32,
            ),
        ] {
            ctx.memory.write::<u64>(OUT, 0);
            ctx.memory.write::<u64>(OUT + 8, size);
            let args = [
                mapping,
                THIS_PROCESS,
                OUT.into(),
                0,
                0,
                0,
                u64::from(OUT) + 8,
                P | 1,
                P,
                P | 4,
            ];
            let r = call(ctx, crate::ntdll::NtMapViewOfSection_win64, &args);
            rows.row(name, r.0 as u32, status);
        }
        rows.done();
    });
}

/// VirtualUnlock takes the size as VirtualLock does.
#[test]
fn unlocking() {
    in_own_process(concat!(module_path!(), "::unlocking"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();
        let p = block(ctx, 0x3000);
        let r = call(ctx, VirtualUnlock_win64, &[p, MAX]);
        rows.row("VirtualUnlock max", yes_no(r), (1, UNTOUCHED));
        let r = call(ctx, VirtualUnlock_win64, &[p, HUGE]);
        rows.row("VirtualUnlock huge", yes_no(r), (0, 5));
        rows.done();
    });
}

/// No block of memory is 4 GB long here, whatever the low half of the length.
#[test]
fn pointer_checks() {
    in_own_process(concat!(module_path!(), "::pointer_checks"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();
        let p = block(ctx, 0x3000);
        for (name, size, bad) in [
            ("IsBadReadPtr of 0x3000", 0x3000, 0),
            ("IsBadReadPtr low 0", LOW_0, 1),
            ("IsBadReadPtr of 4 GB", 0x1_0000_0000, 1),
        ] {
            let r = call(ctx, IsBadReadPtr_win64, &[p, size]);
            rows.row(name, yes_no(r).0, bad);
        }
        rows.done();
    });
}

/// CoTaskMemAlloc, CoTaskMemRealloc and IMalloc: no block of the size's low half, and the old
/// block stays.
#[test]
fn task_allocator() {
    in_own_process(concat!(module_path!(), "::task_allocator"), || {
        use crate::ole32::{CoTaskMemAlloc_win64, CoTaskMemRealloc_win64, IMalloc};
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();
        let heap = u64::from(crate::kernel32::lock().process_heap.addr);

        let r = call(ctx, CoTaskMemAlloc_win64, &[LOW_16]);
        rows.row("CoTaskMemAlloc low 16", r, (0, 8));
        let r = call(ctx, CoTaskMemRealloc_win64, &[0, LOW_16]);
        rows.row("CoTaskMemRealloc of NULL low 16", r, (0, 8));
        let r = call(ctx, IMalloc::Alloc_win64, &[P | 0x5000, LOW_16]);
        rows.row("IMalloc::Alloc low 16", r, (0, 8));

        for (name, size) in [("low 16", LOW_16), ("low 0", LOW_0)] {
            let (p, _) = call(ctx, CoTaskMemAlloc_win64, &[16]);
            assert_ne!(p, 0);
            let r = call(ctx, CoTaskMemRealloc_win64, &[p, size]);
            rows.row(&format!("CoTaskMemRealloc {name}"), r, (0, 8));
            let live = crate::kernel32::lock()
                .process_heap
                .is_live(&ctx.memory, p as u32);
            rows.row(
                &format!("CoTaskMemRealloc {name}: the block is kept"),
                live,
                true,
            );
            if live {
                let size = call(ctx, HeapSize_win64, &[heap, P, p]).0;
                rows.row(
                    &format!("CoTaskMemRealloc {name}: the block after it"),
                    size,
                    16,
                );
            }
        }
        let (p, _) = call(ctx, CoTaskMemAlloc_win64, &[16]);
        let r = call(ctx, IMalloc::Realloc_win64, &[P | 0x5000, p, LOW_16]);
        rows.row("IMalloc::Realloc low 16", r, (0, 8));
        rows.done();
    });
}

/// A size inside the address space that can't be had is a lack of memory, not a bad argument.
#[test]
fn reserving_more_than_is_free() {
    in_own_process(
        concat!(module_path!(), "::reserving_more_than_is_free"),
        || {
            let mut ctx = process();
            let mut rows = Rows::default();
            let r = call(
                &mut ctx,
                VirtualAlloc_win64,
                &[0, 0x7f00_0000_0000, RESERVE, P | 4],
            );
            rows.row("VirtualAlloc reserve of more than is free", r, (0, 8));
            rows.done();
        },
    );
}
