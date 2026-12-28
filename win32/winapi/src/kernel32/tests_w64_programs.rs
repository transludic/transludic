//! Functions two 64-bit test programs of ticket 3574 import: WriteProcessMemory (Wine's test
//! dlls/kernel32/tests/virtual.c), ___mb_cur_max_func (MB_CUR_MAX in mingw's stdlib.h), and
//! EncodePointer/DecodePointer of a whole 64-bit pointer.

use super::*;
use crate::test_util::in_own_process;
use runtime::Context;

const SRC: u32 = 0x3000;
const DST: u32 = 0x3020;
const COUNT: u32 = 0x3040;
/// GetCurrentProcess().
const SELF: u32 = u32::MAX;

/// A process with the low 64 KB mapped.
fn process() -> Context {
    const SIZE: usize = 0x10_0000;
    let ctx = crate::test_util::context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    let mut m = crate::kernel32::mappings();
    m.set_limit(SIZE);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    drop(m);
    lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

#[test]
fn write_process_memory() {
    in_own_process(concat!(module_path!(), "::write_process_memory"), || {
        let mut ctx = process();
        ctx.memory.write::<u32>(SRC, 0x0063_6261);
        ctx.memory.write::<u64>(COUNT, 0xcccc_cccc_cccc_cccc);
        assert!(WriteProcessMemory(
            &mut ctx,
            SELF,
            DST,
            SRC,
            crate::Uptr(4),
            COUNT
        ));
        assert_eq!(ctx.memory.read::<u32>(DST), 0x0063_6261);
        assert_eq!(ctx.memory.read::<u64>(COUNT), 0xcccc_cccc_0000_0004);

        // A source that isn't memory: ERROR_PARTIAL_COPY, nothing written.
        assert!(!WriteProcessMemory(
            &mut ctx,
            SELF,
            DST,
            0,
            crate::Uptr(4),
            COUNT
        ));
        assert_eq!(GetLastError(&mut ctx), 299);
        assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
        assert_eq!(ctx.memory.read::<u32>(DST), 0x0063_6261);

        // Nor is a NULL destination written.
        assert!(!WriteProcessMemory(
            &mut ctx,
            SELF,
            0,
            SRC,
            crate::Uptr(4),
            COUNT
        ));
    });
}

#[cfg(feature = "x64")]
#[test]
fn write_process_memory_x64() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::write_process_memory_x64"),
        || {
            let mut ctx = process();
            ctx.memory.write::<u32>(SRC, 0x0063_6261);
            ctx.memory.write::<u64>(COUNT, 0xcccc_cccc_cccc_cccc);
            let args = [u64::MAX, DST.into(), SRC.into(), 4, COUNT.into()];
            assert_eq!(call_win64(&mut ctx, WriteProcessMemory_win64, &args), 1);
            assert_eq!(ctx.memory.read::<u32>(DST), 0x0063_6261);
            assert_eq!(ctx.memory.read::<u64>(COUNT), 4);
            // A SIZE_T of 4 GB and 4 bytes is not 4 bytes.
            ctx.memory.write::<u32>(DST, 0);
            let huge = [
                u64::MAX,
                DST.into(),
                SRC.into(),
                0x1_0000_0004,
                COUNT.into(),
            ];
            assert_eq!(call_win64(&mut ctx, WriteProcessMemory_win64, &huge), 0);
            assert_eq!(ctx.memory.read::<u32>(DST), 0);
            assert_eq!(ctx.memory.read::<u64>(COUNT), 0);
        },
    );
}

#[test]
fn mb_cur_max_func_of_the_c_locale() {
    in_own_process(
        concat!(module_path!(), "::mb_cur_max_func_of_the_c_locale"),
        || {
            let mut ctx = process();
            assert_eq!(crate::msvcrt::___mb_cur_max_func(&mut ctx), 1);
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn encode_pointer_x64() {
    use crate::test_util::call_win64;
    let mut ctx = crate::test_util::context();
    let p = 0x1234_5678_9abc_def0;
    let encoded = call_win64(&mut ctx, EncodePointer_win64, &[p]);
    assert_eq!(call_win64(&mut ctx, DecodePointer_win64, &[encoded]), p);
}

/// The rows of testdata/flush_icache.wine.txt (flush_icache.w64.wine.txt has the same): TRUE for
/// every handle and range, with the last error as it was.
#[test]
fn flush_instruction_cache_takes_any_handle_and_range() {
    let mut ctx = crate::test_util::context();
    let rows = include_str!("testdata/flush_icache.wine.txt");
    for (name, handle, base, size) in [
        ("own process", SELF, 0x3000, 0x1000),
        ("own process, all", SELF, 0, 0),
        ("own process, size 0", SELF, 0x3000, 0),
        ("own process, NULL with a size", SELF, 0, 0x1000),
        ("own process, address not mapped", SELF, 0x10, 4),
        ("NULL handle", 0, 0x3000, 6),
        ("closed handle", 0x7ff0, 0x3000, 6),
        ("this thread", SELF - 1, 0x3000, 6),
    ] {
        assert!(
            rows.contains(&format!("\n{name}: 1 3735928559\n")),
            "{name}"
        );
        set_last_error(0xdead_beef);
        assert!(
            FlushInstructionCache(&mut ctx, handle, crate::Uptr(base), crate::Uptr(size)),
            "{name}"
        );
        assert_eq!(last_error(), 0xdead_beef, "{name}");
    }
}

#[cfg(feature = "x64")]
#[test]
fn flush_instruction_cache_x64() {
    use crate::test_util::call_win64;
    let mut ctx = crate::test_util::context();
    let own = u64::MAX;
    for (base, size) in [(0x3000, 6), (0, 0), (0x1_4000_0000, 0x1_0000_0000)] {
        let ret = call_win64(&mut ctx, FlushInstructionCache_win64, &[own, base, size]);
        assert_eq!(ret, 1, "{base:#x} {size:#x}");
    }
}

/// testdata/affinity.wine.txt and affinity.w64.wine.txt: a handle that is no process gives
/// FALSE with ERROR_INVALID_HANDLE and leaves both masks.
#[test]
fn affinity_mask_of_no_process() {
    in_own_process(
        concat!(module_path!(), "::affinity_mask_of_no_process"),
        || {
            let mut ctx = process();
            // "a thread's handle", "NULL", "0xdead0"
            for h in [-2i32 as u32, 0, 0xdead0] {
                ctx.memory.write::<u64>(COUNT, 0xcccc_cccc_cccc_cccc);
                set_last_error(0xdead_beef);
                assert!(!GetProcessAffinityMask(&mut ctx, h, COUNT, COUNT + 4));
                assert_eq!(crate::kernel32::GetLastError(&mut ctx), 6, "{h:#x}");
                assert_eq!(ctx.memory.read::<u64>(COUNT), 0xcccc_cccc_cccc_cccc);
            }
            // "GetCurrentProcess()": the masks are written, the last error is kept.
            set_last_error(0xdead_beef);
            assert!(GetProcessAffinityMask(&mut ctx, u32::MAX, COUNT, COUNT + 4));
            assert_eq!(crate::kernel32::GetLastError(&mut ctx), 0xdead_beef);
            assert_eq!(ctx.memory.read::<u64>(COUNT), 0x1_0000_0001);
        },
    );
}
