//! OVERLAPPED as a 64-bit program lays it out, through the Win64 wrappers: Internal +0 and
//! InternalHigh +8 are ULONG_PTR, Offset +16, OffsetHigh +20, hEvent +24, 32 bytes
//! (Microsoft's "OVERLAPPED structure (minwinbase.h)", minwinbase.h). Offsets, counts and
//! errors as in tests_overlapped.rs.

use super::tests_overlapped::*;
use super::*;
use crate::test_util::{call_win64, context, in_own_process};
use runtime::Context;

/// What stays in Internal's upper half: only the NTSTATUS is written into it
/// (probe/overlapped_x64.c).
const UNWRITTEN: u64 = u64::from_ne_bytes([FILL; 8]) & 0xffff_ffff_0000_0000;

/// A 64-bit OVERLAPPED at OV, all of it and the memory after it filled. `decoy` is put where
/// the 32-bit layout has its Offset and hEvent (+8, +16 is the real Offset here).
fn overlapped(ctx: &mut Context, offset: u64, event: u32) {
    ctx.memory.write::<[u8; 48]>(OV, [FILL; 48]);
    ctx.memory.write::<u64>(OV + 8, 1); // InternalHigh: the 32-bit layout's Offset
    ctx.memory.write::<u64>(OV + 16, offset);
    ctx.memory.write::<u64>(OV + 24, event as u64);
}

fn fields(ctx: &Context) -> (u64, u64) {
    (ctx.memory.read::<u64>(OV), ctx.memory.read::<u64>(OV + 8))
}

fn read(ctx: &mut Context, h: crate::HANDLE, n: u32) -> u64 {
    ctx.memory.write::<u32>(COUNT, 0xdead);
    let args = [h.to_raw(), BUF, n, COUNT, OV].map(u64::from);
    call_win64(ctx, ReadFile_win64, &args)
}

fn result(ctx: &mut Context, h: crate::HANDLE, wait: bool) -> u64 {
    ctx.memory.write::<u32>(COUNT, 0xdead);
    let args = [h.to_raw(), OV, COUNT, wait as u32].map(u64::from);
    call_win64(ctx, GetOverlappedResult_win64, &args)
}

#[test]
fn read_and_write_at_the_overlapped_offset() {
    in_own_process(
        concat!(module_path!(), "::read_and_write_at_the_overlapped_offset"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            let (h, path) = open("rw64", b"0123456789");
            let ev = event(&mut ctx);

            overlapped(&mut ctx, 4, ev);
            assert_eq!(read(&mut ctx, h, 3), 1);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 3);
            assert_eq!(&bytes::<3>(&ctx, BUF), b"456");
            assert_eq!(position(&mut ctx, h), 7);
            assert_eq!(
                fields(&ctx),
                (UNWRITTEN, 3),
                "Internal's low half, all of InternalHigh"
            );
            assert_eq!(ctx.memory.read::<u64>(OV + 16), 4);
            assert_eq!(ctx.memory.read::<u64>(OV + 24), ev as u64);
            assert_eq!(bytes::<16>(&ctx, OV + 32), [FILL; 16], "past the structure");
            assert!(signaled(&mut ctx, ev));
            assert_eq!(result(&mut ctx, h, false), 1);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 3);

            let ev = event(&mut ctx);
            overlapped(&mut ctx, 20, ev);
            ctx.memory.write::<[u8; 4]>(BUF, *b"TeSt");
            let args = [h.to_raw(), BUF, 4, COUNT, OV].map(u64::from);
            assert_eq!(call_win64(&mut ctx, WriteFile_win64, &args), 1);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 4);
            assert_eq!(position(&mut ctx, h), 24);
            assert_eq!(fields(&ctx), (UNWRITTEN, 4));
            assert_eq!(bytes::<16>(&ctx, OV + 32), [FILL; 16], "past the structure");
            assert!(signaled(&mut ctx, ev));
            let data = std::fs::read(&path).unwrap();
            assert_eq!(&data[20..], b"TeSt");
            CloseHandle(&mut ctx, h);
            std::fs::remove_file(path).unwrap();
        },
    );
}

#[test]
fn read_past_the_end() {
    in_own_process(concat!(module_path!(), "::read_past_the_end"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        let (h, path) = open("eof64", b"0123456789");
        for offset in [10, 1 << 32] {
            overlapped(&mut ctx, offset, 0);
            assert_eq!(read(&mut ctx, h, 3), 0);
            assert_eq!(GetLastError(&mut ctx), ERROR_HANDLE_EOF);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
            let internal = UNWRITTEN | u64::from(STATUS_END_OF_FILE);
            assert_eq!(fields(&ctx), (internal, 0));
            assert_eq!(result(&mut ctx, h, true), 0);
            assert_eq!(GetLastError(&mut ctx), ERROR_HANDLE_EOF);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
        }
        CloseHandle(&mut ctx, h);
        std::fs::remove_file(path).unwrap();
    });
}

#[test]
fn pending_result_without_wait() {
    in_own_process(
        concat!(module_path!(), "::pending_result_without_wait"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            overlapped(&mut ctx, 0, 0);
            ctx.memory.write::<u64>(OV, 0x103); // STATUS_PENDING
            assert_eq!(result(&mut ctx, crate::HANDLE::from_raw(0), false), 0);
            assert_eq!(GetLastError(&mut ctx), 996);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0xdead);
        },
    );
}
