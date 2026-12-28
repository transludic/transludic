//! The 32-bit recordings of the size probes, for 32-bit callers: testdata/huge_sizes.wine.txt
//! ("huge" is 0x7fff0000 there, "max" all ones) and testdata/heap_info64.wine.txt. A row where
//! ours is known to differ is listed with ours and the reason. Also the rows of the 64-bit
//! recording that tests_w64_sizes leaves out.

use super::*;
use crate::HANDLE;
use crate::heap::Heap;
use crate::test_util::{context, context_with, in_own_process};
use runtime::Context;

const UNTOUCHED: u32 = 0xdead_beef;
const HUGE: u32 = 0x7fff_0000;
const MAX: u32 = u32::MAX;
const OUT: u32 = 0x4000;
const BUF: u32 = 0x4100;
const THIS_PROCESS: u32 = u32::MAX;

/// (returned non-zero, last error)
type Answer = (u32, u32);

/// A row: its name, ours, the recorded answer and, where ours is known to differ, ours and why.
struct Row {
    name: String,
    got: Answer,
    recorded: Answer,
    differs: Option<(Answer, &'static str)>,
}

#[derive(Default)]
struct Rows(Vec<Row>);

impl Rows {
    fn same(&mut self, name: impl Into<String>, got: Answer, recorded: Answer) {
        self.0.push(Row {
            name: name.into(),
            got,
            recorded,
            differs: None,
        });
    }

    fn differs(
        &mut self,
        name: impl Into<String>,
        got: Answer,
        recorded: Answer,
        ours: Answer,
        why: &'static str,
    ) {
        self.0.push(Row {
            name: name.into(),
            got,
            recorded,
            differs: Some((ours, why)),
        });
    }

    fn check(&self) {
        let wrong: Vec<String> = self
            .0
            .iter()
            .filter_map(|row| {
                let (want, why) = row.differs.unwrap_or((row.recorded, "recorded"));
                (row.got != want).then(|| {
                    format!(
                        "{}: got {:x?}, want {want:x?} ({why}); recorded {:x?}",
                        row.name, row.got, row.recorded
                    )
                })
            })
            .collect();
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    }
}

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

fn answer(ctx: &mut Context, call: impl FnOnce(&mut Context) -> u32) -> Answer {
    SetLastError(ctx, UNTOUCHED);
    let result = call(ctx);
    (u32::from(result != 0), GetLastError(ctx))
}

/// Rows "HeapAlloc ...", "HeapReAlloc ...", "the block's size after it: 16", "LocalAlloc ...",
/// "GlobalAlloc ...", "GlobalReAlloc ...", "its size after it: 16".
#[test]
fn heap_functions() {
    in_own_process(concat!(module_path!(), "::heap_functions"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let heap = crate::kernel32::lock().process_heap.addr;
        let fixed = HeapCreate(ctx, 0, 0x1000, 0x1_0000);
        assert_ne!(fixed, 0);
        let block = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 16);
        let global = GlobalAlloc(ctx, GMEM::MOVEABLE, 16);
        assert!(block != 0 && global != 0);
        let mut rows = Rows::default();
        for size in [HUGE, MAX] {
            let got = answer(ctx, |c| HeapAlloc(c, heap, HEAP_FLAGS::empty(), size));
            rows.same(format!("HeapAlloc {size:#x}"), got, (0, 8));
            let got = answer(ctx, |c| HeapAlloc(c, heap, HEAP_FLAGS::ZERO_MEMORY, size));
            rows.same(format!("HeapAlloc zeroed {size:#x}"), got, (0, 8));
            let got = answer(ctx, |c| HeapAlloc(c, fixed, HEAP_FLAGS::empty(), size));
            rows.same(format!("HeapAlloc of a fixed heap {size:#x}"), got, (0, 8));
            for flags in [HEAP_FLAGS::empty(), HEAP_FLAGS::REALLOC_IN_PLACE_ONLY] {
                let got = answer(ctx, |c| {
                    HeapReAlloc(c, heap, flags, crate::Ptr::new(block), size)
                });
                rows.same(format!("HeapReAlloc {flags:?} {size:#x}"), got, (0, 8));
            }
            for flags in [0, 2] {
                let got = answer(ctx, |c| LocalAlloc(c, flags, size));
                rows.same(format!("LocalAlloc {flags} {size:#x}"), got, (0, 8));
                let got = answer(ctx, |c| GlobalAlloc(c, GMEM::from_bits_retain(flags), size));
                rows.same(format!("GlobalAlloc {flags} {size:#x}"), got, (0, 8));
            }
            let got = answer(ctx, |c| GlobalReAlloc(c, global, size, GMEM::MOVEABLE));
            rows.same(format!("GlobalReAlloc {size:#x}"), got, (0, 8));
            assert_eq!(HeapSize(ctx, heap, 0, crate::Ptr::new(block)), 16);
            assert_eq!(GlobalSize(ctx, global), 16);
        }
        rows.check();
    });
}

/// Rows "HeapCreate ...", "VirtualAlloc ...", "VirtualProtect ...", "protection after it: 0x4,
/// size 0x3000", "VirtualFree decommit ...", "state after it: 0x1000", "VirtualLock ...",
/// "VirtualQuery length ...".
#[test]
fn virtual_functions() {
    in_own_process(concat!(module_path!(), "::virtual_functions"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();
        const NO_ROOM: &str = "no room in guest memory is error 8 here, whatever the size";
        for kind in [0x2000, 0x3000] {
            let mut alloc =
                |size| answer(ctx, |c| VirtualAlloc(c, crate::Ptr::new(0), size, kind, 4));
            let (huge, max) = (alloc(HUGE), alloc(MAX));
            rows.same(format!("VirtualAlloc {kind:#x} huge"), huge, (0, 8));
            rows.differs(
                format!("VirtualAlloc {kind:#x} max"),
                max,
                (0, 487),
                (0, 8),
                NO_ROOM,
            );
        }
        let initial = answer(ctx, |c| HeapCreate(c, 0, HUGE, 0));
        rows.same("HeapCreate initial huge", initial, (0, 8));
        let maximum = answer(ctx, |c| HeapCreate(c, 0, 0x1000, HUGE));
        rows.same("HeapCreate maximum huge", maximum, (0, 8));
        let initial = answer(ctx, |c| HeapCreate(c, 0, MAX, 0));
        rows.differs(
            "HeapCreate initial max",
            initial,
            (1, UNTOUCHED),
            (0, 8),
            NO_ROOM,
        );
        let maximum = answer(ctx, |c| HeapCreate(c, 0, 0x1000, MAX));
        rows.same("HeapCreate maximum max", maximum, (0, 8));

        let p = VirtualAlloc(ctx, crate::Ptr::new(0), 0x3000, 0x3000, 4);
        assert_ne!(p, 0);
        // (State, Protect, RegionSize) of the 32-bit MEMORY_BASIC_INFORMATION.
        let query = |ctx: &mut Context| {
            assert_eq!(VirtualQuery(ctx, p, BUF, 28), 28);
            let field = |at| ctx.memory.read::<u32>(BUF + at);
            (field(16), field(20), field(12))
        };
        for size in [HUGE, MAX] {
            let got = answer(ctx, |c| u32::from(VirtualProtect(c, p, size, 2, OUT)));
            rows.differs(
                format!("VirtualProtect {size:#x}"),
                got,
                (0, 87),
                (0, 487),
                "a range past the allocation is ERROR_INVALID_ADDRESS here",
            );
            assert_eq!(query(ctx), (0x1000, 4, 0x3000));
            let got = answer(ctx, |c| {
                u32::from(VirtualFree(c, crate::Ptr::new(p), size, 0x4000))
            });
            rows.same(format!("VirtualFree decommit {size:#x}"), got, (0, 87));
            assert_eq!(query(ctx).0, 0x1000);
            let got = answer(ctx, |c| u32::from(VirtualLock(c, p, size)));
            rows.differs(
                format!("VirtualLock {size:#x}"),
                got,
                (0, 5),
                (1, UNTOUCHED),
                "VirtualLock locks nothing and checks no 32-bit range",
            );
            let got = answer(ctx, |c| VirtualQuery(c, p, BUF, size));
            rows.same(
                format!("VirtualQuery length {size:#x}"),
                got,
                (1, UNTOUCHED),
            );
        }
        rows.check();
    });
}

/// Rows "MapViewOfFile ...", "CreateFileMapping of 2^62 bytes" (and ", reserved"),
/// "ReadProcessMemory huge", "read 0", "WriteProcessMemory huge", "written 0".
#[test]
fn views_and_process_memory() {
    in_own_process(
        concat!(module_path!(), "::views_and_process_memory"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let invalid = HANDLE::from_raw(u32::MAX);
            let mapping = CreateFileMappingA(ctx, invalid, 0, 4, 0, 0x2000, 0);
            assert_ne!(mapping.to_raw(), 0);
            let mut rows = Rows::default();
            let huge = answer(ctx, |c| MapViewOfFile(c, mapping, 2, 0, 0, HUGE));
            rows.same("MapViewOfFile huge", huge, (0, 5));
            let max = answer(ctx, |c| MapViewOfFile(c, mapping, 2, 0, 0, MAX));
            rows.differs(
                "MapViewOfFile max",
                max,
                (0, 487),
                (0, 5),
                "a view longer than its section is ERROR_ACCESS_DENIED here",
            );
            // PAGE_READWRITE, alone and with SEC_RESERVE.
            for protect in [4, 0x0400_0004] {
                let got = answer(ctx, |c| {
                    CreateFileMappingA(c, invalid, 0, protect, 0x4000_0000, 0, 0).to_raw()
                });
                rows.differs(
                    format!("CreateFileMapping of 2^62 bytes, protect {protect:#x}"),
                    got,
                    (1, 0),
                    (0, 87),
                    "a paging-file mapping of 4 GB or more is refused: it is backed at once",
                );
            }
            let p = VirtualAlloc(ctx, crate::Ptr::new(0), 0x1000, 0x3000, 4);
            assert_ne!(p, 0);
            ctx.memory.write::<u32>(OUT, 5);
            let read = answer(ctx, |c| {
                let size = crate::Uptr(HUGE.into());
                u32::from(ReadProcessMemory(c, THIS_PROCESS, p, BUF, size, OUT))
            });
            rows.same("ReadProcessMemory huge", read, (0, 998));
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            ctx.memory.write::<u32>(OUT, 5);
            let written = answer(ctx, |c| {
                let size = crate::Uptr(HUGE.into());
                u32::from(WriteProcessMemory(c, THIS_PROCESS, p, BUF, size, OUT))
            });
            rows.same("WriteProcessMemory huge", written, (0, 299));
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            rows.check();
        },
    );
}

/// heap_info64.wine.txt "begin, ..." (the recording presets pending 7 and context 0x55).
#[test]
fn init_once_words() {
    in_own_process(concat!(module_path!(), "::init_once_words"), || {
        let mut ctx = context();
        let (once, pending, context) = (0x2000, 0x2010, 0x2020);
        // (flags, word, returned, pending, last error, context)
        for (flags, word, returned, pends, error, found) in [
            (1, 0x4, false, 7, 31, 0x55),
            (1, 0x1000, false, 7, 31, 0x55),
            (1, 0x1002, true, 0, UNTOUCHED, 0x1000),
            (2, 0x1002, true, 0, UNTOUCHED, 0x1000),
            (2, 0x1003, true, 1, UNTOUCHED, 0x55),
        ] {
            ctx.memory.write::<u32>(once, word);
            ctx.memory.write::<u32>(pending, 7);
            ctx.memory.write::<u32>(context, 0x55);
            SetLastError(&mut ctx, UNTOUCHED);
            let got = InitOnceBeginInitialize(&mut ctx, once, flags, pending, context);
            let after = (
                got,
                ctx.memory.read::<u32>(pending),
                GetLastError(&mut ctx),
                ctx.memory.read::<u32>(once),
                ctx.memory.read::<u32>(context),
            );
            assert_eq!(
                after,
                (returned, pends, error, word, found),
                "flags {flags}, word {word:#x}"
            );
        }
    });
}

/// heap_info64.wine.txt "HeapSetInformation ...", "HeapQueryInformation, ...".
#[test]
fn heap_information() {
    in_own_process(concat!(module_path!(), "::heap_information"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let heap = HeapCreate(ctx, 0, 0, 0);
        assert_ne!(heap, 0);
        ctx.memory.write::<u32>(BUF, 2);
        // "compatibility, length 0/4/8/12", "termination", "class 77", in this order.
        for (class, length, recorded) in [
            (0, 0, (0, 122)),
            (0, 4, (1, UNTOUCHED)),
            (0, 8, (0, 31)),
            (0, 12, (0, 31)),
            (1, 0, (1, UNTOUCHED)),
            (77, 0, (1, UNTOUCHED)),
        ] {
            let got = answer(ctx, |c| {
                u32::from(HeapSetInformation(c, heap, class, BUF, length))
            });
            assert_eq!(got, recorded, "class {class}, length {length}");
        }
        for (length, recorded, value) in [
            (0, (0, 122), 0xaaaa_aaaa),
            (4, (1, UNTOUCHED), 2),
            (8, (1, UNTOUCHED), 2),
        ] {
            ctx.memory.write::<u32>(BUF, 0xaaaa_aaaa);
            ctx.memory.write::<u32>(BUF + 4, 0xaaaa_aaaa);
            ctx.memory.write::<u32>(OUT, 0);
            let got = answer(ctx, |c| {
                let length = crate::Uptr(length);
                u32::from(HeapQueryInformation(c, heap, 0, BUF, length, OUT))
            });
            assert_eq!(got, recorded, "length {length}");
            assert_eq!(ctx.memory.read::<u32>(BUF), value, "length {length}");
            assert_eq!(ctx.memory.read::<u32>(BUF + 4), 0xaaaa_aaaa);
            assert_eq!(ctx.memory.read::<u32>(OUT), 4);
        }
    });
}

/// heap_info64.wine.txt "PROCESS_HEAP_ENTRY: 28 bytes, cbData 4, ... wFlags 10", "HeapWalk
/// ..." and "RtlWalkHeap ...".
#[test]
fn walk_heap_entries() {
    in_own_process(concat!(module_path!(), "::walk_heap_entries"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let heap = HeapCreate(ctx, 0, 0, 0);
        let a = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 100);
        let b = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 33);
        assert!(a != 0 && b != 0);
        let entry = BUF;

        assert!(crate::guest::fill(&mut ctx.memory, entry, 64, 0));
        let (mut seen, mut steps) = (0, 0);
        let status = loop {
            let status = crate::ntdll::RtlWalkHeap(ctx, heap, entry);
            steps += 1;
            if status != 0 || steps > 50 {
                break status;
            }
            let data = ctx.memory.read::<u32>(entry);
            for (block, size) in [(a, 100), (b, 33)] {
                if data == block {
                    seen += 1;
                    assert_eq!(ctx.memory.read::<u32>(entry + 4), size);
                    assert_eq!(ctx.memory.read::<u8>(entry + 9), 0, "region");
                    assert_eq!(ctx.memory.read::<u16>(entry + 10), 0x4011);
                }
            }
        };
        assert_eq!(seen, 2);
        assert_eq!(status, 0x8000_001a);

        assert!(crate::guest::fill(&mut ctx.memory, entry, 28, 0));
        let (mut seen, mut steps) = (0, 0);
        while HeapWalk(ctx, heap, entry) && steps < 50 {
            steps += 1;
            let data = ctx.memory.read::<u32>(entry);
            for (block, size) in [(a, 100), (b, 33)] {
                if data == block {
                    seen += 1;
                    assert_eq!(ctx.memory.read::<u32>(entry + 4), size);
                    assert_eq!(ctx.memory.read::<u16>(entry + 10), 4);
                }
            }
        }
        assert_eq!(seen, 2);
        assert_eq!(GetLastError(ctx), 259);
    });
}

/// heap_info64.wine.txt "attribute list of 1/2/3", "one byte short", "enough", "parent
/// process", "handle list", "mitigation" and "protection".
#[test]
fn attribute_list() {
    in_own_process(concat!(module_path!(), "::attribute_list"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let (size, list, value) = (0x2000, 0x2100, 0x2200);
        for (count, bytes) in [(1, 32), (2, 44), (3, 56)] {
            ctx.memory.write::<u32>(size, 0);
            let got = answer(ctx, |c| {
                u32::from(InitializeProcThreadAttributeList(c, 0, count, 0, size))
            });
            assert_eq!(got, (0, 122));
            assert_eq!(ctx.memory.read::<u32>(size), bytes);
        }
        for (room, recorded) in [(55, (0, 122)), (56, (1, UNTOUCHED))] {
            ctx.memory.write::<u32>(size, room);
            let got = answer(ctx, |c| {
                u32::from(InitializeProcThreadAttributeList(c, list, 3, 0, size))
            });
            assert_eq!(got, recorded, "{room} bytes");
            assert_eq!(ctx.memory.read::<u32>(size), 56);
        }
        // (attribute, size, answer), in the order of the recorded calls.
        for (attribute, bytes, recorded) in [
            (0x2_0000, 4, (1, UNTOUCHED)),
            (0x2_0000, 8, (0, 24)),
            (0x2_0000, 16, (0, 24)),
            (0x2_0002, 0, (1, UNTOUCHED)),
            (0x2_0002, 4, (0, 698)),
            (0x2_0002, 12, (0, 698)),
            (0x2_0002, 16, (0, 698)),
            (0x2_0007, 4, (1, UNTOUCHED)),
            (0x2_0007, 8, (0, 31)),
            (0x2_000b, 4, (0, 31)),
            (0x2_000b, 8, (0, 31)),
        ] {
            let got = answer(ctx, |c| {
                let bytes = crate::Uptr(bytes);
                u32::from(UpdateProcThreadAttribute(
                    c, list, 0, attribute, value, bytes, 0, 0,
                ))
            });
            assert_eq!(got, recorded, "{attribute:#x} of {bytes} bytes");
        }
    });
}

/// Rows of huge_sizes.w64.wine.txt: "HeapAlloc of a fixed heap huge/max: 0, last error 8".
/// LocalReAlloc has no row of its own: it answers as "GlobalReAlloc huge/max: 0, last error 8"
/// (it is the same resize of the same blocks), "its size after it: 16".
#[cfg(feature = "x64")]
#[test]
fn fixed_heap_and_local_realloc_x64() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::fixed_heap_and_local_realloc_x64"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let fixed = HeapCreate(ctx, 0, 0x1000, 0x1_0000);
            let local = LocalAlloc(ctx, 2, 16); // LMEM_MOVEABLE
            assert!(fixed != 0 && local != 0);
            const P: u64 = 0x7777_7777_0000_0000;
            for size in [0x7fff_ffff_ffff_0000, u64::MAX, 0x1_0000_0010] {
                SetLastError(ctx, UNTOUCHED);
                let args = [fixed.into(), P, size];
                assert_eq!(call_win64(ctx, HeapAlloc_win64, &args), 0, "{size:#x}");
                assert_eq!(GetLastError(ctx), 8, "{size:#x}");
                SetLastError(ctx, UNTOUCHED);
                let args = [local.into(), size, P | 2];
                assert_eq!(call_win64(ctx, LocalReAlloc_win64, &args), 0, "{size:#x}");
                assert_eq!(GetLastError(ctx), 8, "{size:#x}");
                assert_eq!(LocalSize(ctx, local), 16);
            }
        },
    );
}

/// CreateThread of a 64-bit program with a stack of 0x7fff000000000010 bytes: recorded NULL,
/// error 8 (the review's recording for ticket 3594; no thread starts).
#[cfg(feature = "x64")]
#[test]
fn thread_with_a_huge_stack_x64() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::thread_with_a_huge_stack_x64"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            SetLastError(ctx, UNTOUCHED);
            let args = [0, 0x7fff_0000_0000_0010, 0x40_1000, 0, 0, 0];
            assert_eq!(call_win64(ctx, CreateThread_win64, &args), 0);
            assert_eq!(GetLastError(ctx), 8);
        },
    );
}
