//! OVERLAPPED as a 32-bit program lays it out (tests_overlapped_x64.rs: a 64-bit one): Internal
//! +0, InternalHigh +4, Offset +8, OffsetHigh +12, hEvent +16, 20 bytes (Microsoft's
//! "OVERLAPPED structure (minwinbase.h)"). The offsets, counts, file positions and errors are
//! Wine's dlls/kernel32/tests/file.c test_offset_in_overlapped_structure and
//! test_overlapped_read; STATUS_END_OF_FILE is ntstatus.h's.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

pub(super) const BUF: u32 = 0x3000;
pub(super) const COUNT: u32 = 0x2ff0;
pub(super) const OV: u32 = 0x2000;
pub(super) const FILL: u8 = 0xcc;

pub(super) const ERROR_HANDLE_EOF: u32 = 38;
pub(super) const STATUS_END_OF_FILE: u32 = 0xc000_0011;

/// A file holding `data`, opened for reading and writing as kernel32 keeps files.
pub(super) fn open(name: &str, data: &[u8]) -> (crate::HANDLE, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!("winapi-ov-{}-{name}", std::process::id()));
    std::fs::write(&path, data).unwrap();
    let file = host::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    (lock().objects.add(Object::File(file.into())), path)
}

/// A manual-reset, unsignaled event.
pub(super) fn event(ctx: &mut Context) -> u32 {
    CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0)).to_raw()
}

pub(super) fn signaled(ctx: &mut Context, event: u32) -> bool {
    WaitForSingleObject(ctx, crate::HANDLE::from_raw(event), 0) == 0
}

pub(super) fn position(ctx: &mut Context, h: crate::HANDLE) -> u32 {
    SetFilePointer(ctx, h, 0, Ptr::new(0), Ok(MoveMethod::FILE_CURRENT))
}

pub(super) fn bytes<const N: usize>(ctx: &Context, addr: u32) -> [u8; N] {
    ctx.memory.read::<[u8; N]>(addr)
}

/// A 32-bit OVERLAPPED at OV, the memory after its 20 bytes filled: what is written there is a
/// write past the structure.
fn overlapped(ctx: &mut Context, offset: u64, event: u32) {
    ctx.memory.write::<[u8; 40]>(OV, [FILL; 40]);
    ctx.memory.write::<u32>(OV + 8, offset as u32);
    ctx.memory.write::<u32>(OV + 12, (offset >> 32) as u32);
    ctx.memory.write::<u32>(OV + 16, event);
}

fn fields(ctx: &Context) -> (u32, u32) {
    (ctx.memory.read::<u32>(OV), ctx.memory.read::<u32>(OV + 4))
}

#[test]
fn read_and_write_at_the_overlapped_offset() {
    in_own_process(
        concat!(module_path!(), "::read_and_write_at_the_overlapped_offset"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            let (h, path) = open("rw", b"0123456789");
            let ev = event(&mut ctx);

            overlapped(&mut ctx, 4, ev);
            assert!(ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                3,
                Ptr::new(COUNT),
                Ptr::new(OV)
            ));
            assert_eq!(ctx.memory.read::<u32>(COUNT), 3);
            assert_eq!(&bytes::<3>(&ctx, BUF), b"456");
            assert_eq!(position(&mut ctx, h), 7);
            assert_eq!(fields(&ctx), (0, 3));
            assert_eq!(ctx.memory.read::<u32>(OV + 16), ev);
            assert_eq!(bytes::<20>(&ctx, OV + 20), [FILL; 20], "past the structure");
            assert!(signaled(&mut ctx, ev));
            ctx.memory.write::<u32>(COUNT, 0xdead);
            assert!(GetOverlappedResult(&mut ctx, h.to_raw(), OV, COUNT, false));
            assert_eq!(ctx.memory.read::<u32>(COUNT), 3);

            let ev = event(&mut ctx);
            overlapped(&mut ctx, 20, ev);
            ctx.memory.write::<[u8; 4]>(BUF, *b"TeSt");
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    Ptr::new(BUF),
                    4,
                    Ptr::new(COUNT),
                    Ptr::new(OV)
                ),
                1
            );
            assert_eq!(ctx.memory.read::<u32>(COUNT), 4);
            assert_eq!(position(&mut ctx, h), 24);
            assert_eq!(fields(&ctx), (0, 4));
            assert_eq!(bytes::<20>(&ctx, OV + 20), [FILL; 20], "past the structure");
            assert!(signaled(&mut ctx, ev));
            let data = std::fs::read(&path).unwrap();
            assert_eq!(&data[20..], b"TeSt");
            CloseHandle(&mut ctx, h);
            std::fs::remove_file(path).unwrap();
        },
    );
}

/// An overlapped read at or past the end is ERROR_HANDLE_EOF with 0 bytes, from ReadFile and
/// from GetOverlappedResult, whether the offset is past the end by Offset or by OffsetHigh.
#[test]
fn read_past_the_end() {
    in_own_process(concat!(module_path!(), "::read_past_the_end"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        let (h, path) = open("eof", b"0123456789");
        for offset in [10, 1 << 32] {
            overlapped(&mut ctx, offset, 0);
            ctx.memory.write::<u32>(COUNT, 0xdead);
            assert!(!ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                3,
                Ptr::new(COUNT),
                Ptr::new(OV)
            ));
            assert_eq!(GetLastError(&mut ctx), ERROR_HANDLE_EOF);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
            assert_eq!(fields(&ctx), (STATUS_END_OF_FILE, 0));
            ctx.memory.write::<u32>(COUNT, 0xdead);
            assert!(!GetOverlappedResult(&mut ctx, h.to_raw(), OV, COUNT, true));
            assert_eq!(GetLastError(&mut ctx), ERROR_HANDLE_EOF);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
        }
        CloseHandle(&mut ctx, h);
        std::fs::remove_file(path).unwrap();
    });
}

/// GetOverlappedResult without waiting on an operation still pending: ERROR_IO_INCOMPLETE
/// (Microsoft's "GetOverlappedResult function (ioapiset.h)").
#[test]
fn pending_result_without_wait() {
    in_own_process(
        concat!(module_path!(), "::pending_result_without_wait"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            overlapped(&mut ctx, 0, 0);
            ctx.memory.write::<u32>(OV, 0x103); // STATUS_PENDING
            ctx.memory.write::<u32>(COUNT, 0xdead);
            assert!(!GetOverlappedResult(&mut ctx, 0, OV, COUNT, false));
            assert_eq!(GetLastError(&mut ctx), 996);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0xdead);
        },
    );
}
