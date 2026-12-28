//! GlobalMemoryStatus from 64-bit code: MEMORYSTATUS is 56 bytes there (two DWORDs and six
//! SIZE_T), with GlobalMemoryStatusEx's figures (issue 3506).
// Layout: Microsoft's page of MEMORYSTATUS (winbase.h). Figures: Wine's
// dlls/kernel32/tests/heap.c test_GlobalMemoryStatus 3672-3685 (each field is Ex's, the
// physical ones at most MAXLONGLONG, which these figures are far below).

use super::*;
use crate::test_util::{call_win64, context, in_own_process};

const BUF: u32 = 0x2000;
const EX: u32 = 0x2800;

#[test]
fn fifty_six_bytes_with_the_figures_of_ex() {
    in_own_process(
        concat!(module_path!(), "::fifty_six_bytes_with_the_figures_of_ex"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for i in 0..10u32 {
                ctx.memory.write::<u64>(BUF + 8 * i, 0xcccc_cccc_cccc_cccc);
            }
            set_last_error(0xdeadbeef);
            call_win64(&mut ctx, GlobalMemoryStatus_win64, &[u64::from(BUF)]);
            assert_eq!(GetLastError(&mut ctx), 0xdeadbeef);
            ctx.memory.write::<u32>(EX, 64);
            assert!(GlobalMemoryStatusEx(&mut ctx, EX));
            assert_eq!(ctx.memory.read::<u32>(BUF), 56, "dwLength");
            assert_eq!(
                ctx.memory.read::<u32>(BUF + 4),
                ctx.memory.read::<u32>(EX + 4),
                "dwMemoryLoad"
            );
            // dwTotalPhys ..= dwAvailVirtual at 8 ..= 48, as ullTotalPhys ..= ullAvailVirtual.
            for offset in (8..56).step_by(8) {
                assert_eq!(
                    ctx.memory.read::<u64>(BUF + offset),
                    ctx.memory.read::<u64>(EX + offset),
                    "the field at {offset}"
                );
            }
            // Nothing is cut to 32 bits: with the default guest memory the page file is 4 GB.
            assert_eq!(
                ctx.memory.read::<u64>(BUF + 24),
                4 * runtime::guest_size() as u64
            );
            assert_eq!(ctx.memory.read::<u64>(BUF + 56), 0xcccc_cccc_cccc_cccc);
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
            call_win64(&mut ctx, GlobalMemoryStatus_win64, &[0]);
            assert_eq!(GetLastError(&mut ctx), 998);
        },
    );
}
