// SPDX-License-Identifier: Apache-2.0
//! The last error a 64-bit program wrote at gs:[68h] itself stays after a builtin that succeeds.
//! Recorded under Wine 12 (testdata/heap_tail_modules.w64.wine.txt, "77, TEB = 1234, ...: TEB
//! 1234").
// provenance: clean (recorded values)
#![cfg(feature = "x64")]

use super::*;
use crate::test_util::{call_win64, context_with, in_own_process};

#[test]
fn a_builtin_that_succeeds_keeps_the_programs_error() {
    let name = concat!(
        module_path!(),
        "::a_builtin_that_succeeds_keeps_the_programs_error"
    );
    in_own_process(name, || {
        const SIZE: usize = 0x200_0000;
        let mut ctx = context_with(SIZE);
        init_state(0x40_0000, 0..0);
        {
            let mut m = mappings();
            m.set_limit(SIZE);
            assert!(m.reserve_at("null".into(), 0, 0x10000));
        }
        ctx.cpu.long_mode = true;
        lock().init_thread(&mut ctx, 0x2000);
        let error_at = ctx.cpu64.regs.gs_base as u32 + 0x68;

        call_win64(&mut ctx, SetLastError_win64, &[77]);
        ctx.memory.write::<u32>(error_at, 1234);
        call_win64(&mut ctx, GetCurrentProcessId_win64, &[]);
        let kept = ctx.memory.read::<u32>(error_at);
        assert_eq!(kept, 1234, "GetCurrentProcessId");

        call_win64(&mut ctx, SetLastError_win64, &[77]);
        ctx.memory.write::<u32>(error_at, 1234);
        let args = [u64::MAX, 0, 0, 1];
        let port = call_win64(&mut ctx, CreateIoCompletionPort_win64, &args);
        assert_ne!(port, 0);
        let kept = ctx.memory.read::<u32>(error_at);
        assert_eq!(kept, 1234, "CreateIoCompletionPort");
    });
}
