// SPDX-License-Identifier: Apache-2.0
//! What a 64-bit program reads in its TEB without a call (issue 3712): LastErrorValue at
//! gs:[68h], the PEB at gs:[60h] and GuaranteedStackBytes at gs:[1748h] (Wine's
//! include/winternl.h 1189-1248, TEB64).
// provenance: wine-data include/winternl.h; dlls/kernel32/tests/thread.c 1175-1224 (test
// expectations)
#![cfg(feature = "x64")]

use super::*;
use crate::test_util::{call_win64, context_with, in_own_process};
use runtime::Context;

const BUF: u32 = 0x2_0000;
const PEB: u32 = 0x2000;

/// A 64-bit program's first thread, and where its TEB is.
fn thread() -> (Context, u32) {
    const SIZE: usize = 0x200_0000;
    let mut ctx = context_with(SIZE);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(SIZE);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("block".into(), BUF, 0x1000));
    }
    ctx.cpu.long_mode = true;
    lock().init_thread(&mut ctx, PEB);
    let teb = ctx.cpu64.regs.gs_base as u32;
    assert_ne!(teb, 0);
    (ctx, teb)
}

#[test]
fn the_last_error_is_at_gs_68() {
    in_own_process(
        concat!(module_path!(), "::the_last_error_is_at_gs_68"),
        || {
            let (mut ctx, teb) = thread();
            call_win64(&mut ctx, SetLastError_win64, &[77]);
            assert_eq!(ctx.memory.read::<u32>(teb + 0x68), 77);
            // Another builtin's error: DeleteFileW(NULL) is ERROR_PATH_NOT_FOUND (file.c 1964).
            call_win64(&mut ctx, DeleteFileW_win64, &[0]);
            assert_eq!(ctx.memory.read::<u32>(teb + 0x68), 3);
            // What the program writes there is its last error.
            ctx.memory.write::<u32>(teb + 0x68, 1234);
            assert_eq!(call_win64(&mut ctx, GetLastError_win64, &[]) as u32, 1234);
        },
    );
}

#[test]
fn rtl_get_current_peb_is_at_gs_60() {
    in_own_process(
        concat!(module_path!(), "::rtl_get_current_peb_is_at_gs_60"),
        || {
            let (mut ctx, teb) = thread();
            let peb = ctx.memory.read::<u64>(teb + 0x60);
            assert_eq!(peb, u64::from(PEB));
            ctx.memory.write::<u64>(teb + 0x60, 0x1_1000);
            let got = call_win64(&mut ctx, crate::ntdll::RtlGetCurrentPeb_win64, &[]);
            assert_eq!(got, 0x1_1000);
        },
    );
}

/// thread.c 1175-1224, `size` carried from call to call as there.
#[test]
fn the_stack_guarantee_is_at_gs_1748() {
    in_own_process(
        concat!(module_path!(), "::the_stack_guarantee_is_at_gs_1748"),
        || {
            let (mut ctx, teb) = thread();
            let mut call = |size: Option<u32>| {
                if let Some(size) = size {
                    ctx.memory.write::<u32>(BUF, size);
                }
                let ok = call_win64(&mut ctx, SetThreadStackGuarantee_win64, &[BUF.into()]);
                (
                    ok as u32 & 0xff != 0,
                    ctx.memory.read::<u32>(BUF),
                    ctx.memory.read::<u32>(teb + 0x1748),
                )
            };
            assert_eq!(call(Some(0)), (true, 0, 0));
            assert_eq!(call(Some(0xdead_bef)), (false, 0, 0));
            assert_eq!(last_error(), 87); // ERROR_INVALID_PARAMETER
            assert_eq!(call(Some(200)), (true, 0, 8192));
            assert_eq!(call(Some(5000)), (true, 8192, 8192));
            assert_eq!(call(Some(2000)), (true, 8192, 8192));
            assert_eq!(call(Some(10000)), (true, 8192, 12288));
            assert_eq!(call(None), (true, 12288, 12288));
        },
    );
}
