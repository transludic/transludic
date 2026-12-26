//! LockFileEx and UnlockFileEx from 64-bit code: six arguments, two of them on the stack, and
//! the OVERLAPPED's offset at +16 (tests_lockfileex.rs has the rules).

use super::tests_overlapped::{event, open, signaled};
use super::*;
use crate::test_util::{call_win64, context, in_own_process};
use runtime::Context;

const OV: u32 = 0x2000;

/// A 64-bit OVERLAPPED at OV for a range at `offset`; InternalHigh's bytes, where the 32-bit
/// layout has its Offset, hold another number.
fn at(ctx: &mut Context, offset: u64, event: u32) {
    ctx.memory.write::<u64>(OV, 0xaaaa_aaaa_aaaa_aaaa);
    ctx.memory.write::<u64>(OV + 8, 0x7777);
    ctx.memory.write::<u64>(OV + 16, offset);
    ctx.memory.write::<u64>(OV + 24, event as u64);
}

#[test]
fn lock_and_unlock() {
    in_own_process(concat!(module_path!(), "::lock_and_unlock"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        let (h, path) = open("lock64", b"0123456789");
        let raw = u64::from(h.to_raw());
        let high = (1u64 << 32) + 5;
        let ev = event(&mut ctx);
        // hFile, dwFlags, dwReserved, low, high, lpOverlapped.
        let lock = [raw, 3, 0, 10, 0, u64::from(OV)];
        at(&mut ctx, high, ev);
        assert_eq!(call_win64(&mut ctx, LockFileEx_win64, &lock), 1);
        assert_eq!(ctx.memory.read::<u64>(OV), 0); // to be recorded: probe/lockfileex.c
        assert_eq!(ctx.memory.read::<u64>(OV + 8), 0); // to be recorded: probe/lockfileex.c
        assert!(signaled(&mut ctx, ev)); // to be recorded: probe/lockfileex.c
        at(&mut ctx, high, 0);
        assert_eq!(call_win64(&mut ctx, LockFileEx_win64, &lock), 0);
        assert_eq!(GetLastError(&mut ctx), 33);
        // The range is at `high`, not at the low half or at InternalHigh's number.
        for offset in [5, 0x7777] {
            at(&mut ctx, offset, 0);
            assert_eq!(call_win64(&mut ctx, LockFileEx_win64, &lock), 1);
        }
        // hFile, dwReserved, low, high, lpOverlapped.
        let unlock = [raw, 0, 10, 0, u64::from(OV)];
        at(&mut ctx, high, 0);
        assert_eq!(call_win64(&mut ctx, UnlockFileEx_win64, &unlock), 1);
        assert_eq!(call_win64(&mut ctx, UnlockFileEx_win64, &unlock), 0);
        assert_eq!(GetLastError(&mut ctx), 158);
        CloseHandle(&mut ctx, h);
        std::fs::remove_file(path).unwrap();
    });
}
