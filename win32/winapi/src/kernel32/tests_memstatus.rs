//! GlobalMemoryStatus for a 32-bit caller: MEMORYSTATUS as eight DWORDs, with figures kept
//! low on purpose (issue 457), not GlobalMemoryStatusEx's (tests_memstatus_x64.rs has the
//! 64-bit caller).
// Layout: Microsoft's page of MEMORYSTATUS (winbase.h). The last error: Wine's
// dlls/kernel32/tests/heap.c test_GlobalMemoryStatus 3627-3629.

use super::*;
use crate::test_util::{context, in_own_process};

const BUF: u32 = 0x2000;

#[test]
fn eight_dwords_with_the_low_figures() {
    in_own_process(
        concat!(module_path!(), "::eight_dwords_with_the_low_figures"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for i in 0..16u32 {
                ctx.memory.write::<u32>(BUF + 4 * i, 0xcccc_cccc);
            }
            set_last_error(0xdeadbeef);
            GlobalMemoryStatus(&mut ctx, BUF);
            assert_eq!(GetLastError(&mut ctx), 0xdeadbeef);
            let got: Vec<u32> = (0..8)
                .map(|i| ctx.memory.read::<u32>(BUF + 4 * i))
                .collect();
            // Issue 457's figures: 256 MB of memory, 192 MB free, a 512 MB page file with
            // 384 MB free; the virtual ones are GlobalMemoryStatusEx's.
            assert_eq!(
                got,
                [
                    32,
                    25,
                    256 << 20,
                    192 << 20,
                    512 << 20,
                    384 << 20,
                    0x7ffe_0000,
                    0x6000_0000
                ]
            );
            assert_eq!(ctx.memory.read::<u32>(BUF + 32), 0xcccc_cccc);
        },
    );
}

#[test]
fn a_bad_pointer_is_not_written() {
    in_own_process(
        concat!(module_path!(), "::a_bad_pointer_is_not_written"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            set_last_error(0xdeadbeef);
            GlobalMemoryStatus(&mut ctx, 0);
            // Windows faults; here the call reports ERROR_NOACCESS (guest::bad_pointer).
            assert_eq!(GetLastError(&mut ctx), 998);
        },
    );
}
