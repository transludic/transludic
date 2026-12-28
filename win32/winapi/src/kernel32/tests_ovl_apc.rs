//! ReadFileEx, WriteFileEx and hEvent's low bit (issue 3560). The rows named are those of
//! testdata/overlapped_apc.wine.txt (32-bit; overlapped_apc.w64.wine.txt has the same), a run
//! of probe code against Wine.

use super::*;
use crate::test_util::{CALLBACK_3, ON_CALLBACK, context_of, in_own_process};
use crate::{HANDLE, Ptr, Uptr};
use runtime::Context;
use std::{cell::RefCell, rc::Rc};

const PATH: u32 = 0x2200;
const DATA: u32 = 0x2300;
const COUNT: u32 = 0x2400;
const OV: u32 = 0x2500;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const ERROR_HANDLE_EOF: u32 = 38;
const WAIT_TIMEOUT_ERROR: u32 = 258;
const WAIT_IO: u32 = 0xc0;

/// The completion routine's calls: (error, bytes, OVERLAPPED).
type Calls = Rc<RefCell<Vec<(u32, u32, u32)>>>;

fn start(name: &str, flags: u32) -> (Context, HANDLE, Calls) {
    let mut ctx = context_of(0x20_0000);
    init_state(0x40_0000, 0..0);
    let dir = std::env::temp_dir().join(format!("winapi-ovlapc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    ctx.memory.write::<[u8; 6]>(PATH, *b"f.bin\0");
    let h = CreateFileA(
        &mut ctx,
        Ptr::new(PATH),
        0xc000_0000, // GENERIC_READ | GENERIC_WRITE
        0,
        Ptr::new(0),
        Ok(CreationDisposition::CREATE_ALWAYS),
        flags,
        0,
    );
    assert!(!h.is_invalid());
    let calls = Calls::default();
    let seen = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |_, _, a| {
            seen.borrow_mut().push((a[0], a[1], a[2]))
        }))
    });
    (ctx, h, calls)
}

/// A 32-bit OVERLAPPED at OV, Internal and InternalHigh not yet written.
fn overlapped(ctx: &mut Context, offset: u64, event: u32) {
    ctx.memory.write::<u32>(OV, 0x1111_1111);
    ctx.memory.write::<u32>(OV + 4, 0x2222_2222);
    ctx.memory.write::<u32>(OV + 8, offset as u32);
    ctx.memory.write::<u32>(OV + 12, (offset >> 32) as u32);
    ctx.memory.write::<u32>(OV + 16, event);
}

/// A row: the call was TRUE with last error 0; Internal, InternalHigh, the offset and hEvent
/// afterwards; then the routine, run by one alertable sleep.
#[allow(clippy::too_many_arguments)]
fn row(
    ctx: &mut Context,
    what: &str,
    ret: bool,
    calls: &Calls,
    status: u32,
    bytes: u32,
    error: u32,
    offset: u64,
    event: u32,
) {
    assert!(ret, "{what}");
    assert_eq!(last_error(), 0, "{what}");
    assert!(
        calls.borrow().is_empty(),
        "{what}: only in an alertable wait"
    );
    let fields: [u32; 5] = std::array::from_fn(|i| ctx.memory.read::<u32>(OV + 4 * i as u32));
    let expected = [status, bytes, offset as u32, (offset >> 32) as u32, event];
    assert_eq!(fields, expected, "{what}");
    assert_eq!(SleepEx(ctx, 0, true), WAIT_IO, "{what}");
    assert_eq!(*calls.borrow(), [(error, bytes, OV)], "{what}");
    calls.borrow_mut().clear();
}

fn write_ex(ctx: &mut Context, h: HANDLE, data: &[u8], offset: u64, event: u32) -> bool {
    for (at, &b) in (DATA..).zip(data) {
        ctx.memory.write::<u8>(at, b);
    }
    overlapped(ctx, offset, event);
    set_last_error(0);
    WriteFileEx(ctx, h, DATA, data.len() as u32, OV, CALLBACK_3)
}

fn read_ex(ctx: &mut Context, h: HANDLE, len: u32, offset: u64, event: u32) -> bool {
    ctx.memory.write::<[u8; 16]>(DATA, [0; 16]);
    overlapped(ctx, offset, event);
    set_last_error(0);
    ReadFileEx(ctx, h, DATA, len, OV, CALLBACK_3)
}

/// Rows "WriteFileEx 10 at 0", "hEvent kept: 1", "WriteFileEx 2 at 2", "ReadFileEx 4 at 1",
/// "ReadFileEx 8 at 8", "ReadFileEx 4 at end" and "ReadFileEx 4 at 4 GB".
#[test]
fn read_file_ex_and_write_file_ex_rows() {
    in_own_process(
        concat!(module_path!(), "::read_file_ex_and_write_file_ex_rows"),
        || {
            let (mut ctx, h, calls) = start("rows", FILE_FLAG_OVERLAPPED);
            let ctx = &mut ctx;
            let r = write_ex(ctx, h, b"0123456789", 0, 0x77);
            row(ctx, "WriteFileEx 10 at 0", r, &calls, 0, 10, 0, 0, 0x77);
            let r = write_ex(ctx, h, b"AB", 2, 0);
            row(ctx, "WriteFileEx 2 at 2", r, &calls, 0, 2, 0, 2, 0);

            let r = read_ex(ctx, h, 4, 1, 0x77);
            assert_eq!(&ctx.memory.read::<[u8; 4]>(DATA), b"1AB4");
            row(ctx, "ReadFileEx 4 at 1", r, &calls, 0, 4, 0, 1, 0x77);
            let r = read_ex(ctx, h, 8, 8, 0);
            assert_eq!(&ctx.memory.read::<[u8; 3]>(DATA), b"89\0");
            row(ctx, "ReadFileEx 8 at 8", r, &calls, 0, 2, 0, 8, 0);
            for offset in [10, 1 << 32] {
                let r = read_ex(ctx, h, 4, offset, 0);
                row(
                    ctx,
                    "ReadFileEx at the end",
                    r,
                    &calls,
                    0xc000_0011,
                    0,
                    ERROR_HANDLE_EOF,
                    offset,
                    0,
                );
            }
            assert!(CloseHandle(ctx, h));
        },
    );
}

/// Without FILE_FLAG_OVERLAPPED the recording says nothing: the call still fails with
/// ERROR_HANDLE_EOF and no routine runs.
#[test]
fn read_file_ex_at_the_end_of_a_synchronous_handle() {
    in_own_process(
        concat!(
            module_path!(),
            "::read_file_ex_at_the_end_of_a_synchronous_handle"
        ),
        || {
            let (mut ctx, h, calls) = start("sync", 0);
            let ctx = &mut ctx;
            assert!(!read_ex(ctx, h, 4, 0, 0));
            assert_eq!(last_error(), ERROR_HANDLE_EOF);
            assert_eq!(SleepEx(ctx, 0, true), 0);
            assert!(calls.borrow().is_empty());
            assert!(CloseHandle(ctx, h));
        },
    );
}

/// GetQueuedCompletionStatus without waiting: (TRUE, or the last error; bytes; key).
fn packet(ctx: &mut Context, port: HANDLE) -> (bool, u32, u32, u32) {
    set_last_error(0);
    ctx.memory.write::<[u32; 3]>(COUNT, [0xdead; 3]);
    let r = GetQueuedCompletionStatus(
        ctx,
        port,
        Ptr::new(COUNT),
        Ptr::new(COUNT + 4),
        Ptr::new(COUNT + 8),
        0,
    );
    let [n, key, _] = ctx.memory.read::<[u32; 3]>(COUNT);
    (r, last_error(), n, key)
}

/// Rows "port, no event", "port, again", "port, event", "port, event | 1" and
/// "GetOverlappedResult with event | 1: 1, 3".
#[test]
fn a_low_bit_in_h_event_queues_no_packet() {
    in_own_process(
        concat!(module_path!(), "::a_low_bit_in_h_event_queues_no_packet"),
        || {
            let (mut ctx, h, _) = start("port", FILE_FLAG_OVERLAPPED);
            let ctx = &mut ctx;
            assert!(write_ex(ctx, h, b"0123456789", 0, 0));
            SleepEx(ctx, 0, true);
            let port = CreateIoCompletionPort(ctx, h, HANDLE::null(), Uptr(42), 0);
            assert!(!port.is_null());
            let ev = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            let read = |ctx: &mut Context, event: u32| {
                ResetEvent(ctx, ev);
                overlapped(ctx, 0, event);
                ReadFile(ctx, h, Ptr::new(DATA), 3, Ptr::new(0), Ptr::new(OV));
            };

            read(ctx, 0);
            assert_eq!(packet(ctx, port), (true, 0, 3, 42));
            let (r, error, ..) = packet(ctx, port);
            assert_eq!((r, error), (false, WAIT_TIMEOUT_ERROR), "port, again");

            read(ctx, ev.to_raw());
            assert_eq!(WaitForSingleObject(ctx, ev, 0), 0);
            assert_eq!(packet(ctx, port), (true, 0, 3, 42), "port, event");

            read(ctx, ev.to_raw() | 1);
            assert_eq!(WaitForSingleObject(ctx, ev, 0), 0, "set without the bit");
            let (r, error, ..) = packet(ctx, port);
            assert_eq!((r, error), (false, WAIT_TIMEOUT_ERROR), "port, event | 1");
            ctx.memory.write::<u32>(COUNT, 0);
            assert!(GetOverlappedResult(ctx, h.to_raw(), OV, COUNT, true));
            assert_eq!(ctx.memory.read::<u32>(COUNT), 3);

            assert!(CloseHandle(ctx, port));
            assert!(CloseHandle(ctx, h));
        },
    );
}
