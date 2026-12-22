//! The console's input queue: WriteConsoleInputA, PeekConsoleInputW/A, ReadConsoleInputW/A and
//! ReadConsoleInputExW/A. Ported from Wine's dlls/kernel32/tests/console.c
//! (test_WriteConsoleInputA, test_PeekConsoleInputW, test_ReadConsoleInputExW/A), with Windows'
//! counts where Wine's are todo_wine (a lone mouse move behind a queued one replaces it), and
//! ERROR_INVALID_PARAMETER for bad ReadConsoleInputEx flags from programs/conhost/conhost.c
//! (IOCTL_CONDRV_PEEK / IOCTL_CONDRV_READ_INPUT).

use super::*;
use crate::kernel32::*;
use runtime::Context;

const ERROR_INVALID_HANDLE: u32 = 6;

const IN: u32 = -10i32 as u32;
const OUT: u32 = -11i32 as u32;
const NOREMOVE: u16 = 1;
const NOWAIT: u16 = 2;

fn rd(ctx: &Context, a: u32) -> u32 {
    ctx.memory.read::<u32>(a)
}

/// An INPUT_RECORD at `at`: MOUSE_EVENT with dwEventFlags MOUSE_MOVED.
fn put_mouse(ctx: &mut Context, at: u32) {
    let mut r = [0u8; 20];
    r[0] = 2;
    r[16] = 1;
    crate::guest::write_bytes(&mut ctx.memory, at, &r);
}

/// A KEY_EVENT record at `at`: key down, repeat 1, virtual key and scan code `vk`, char `ch`.
fn put_key(ctx: &mut Context, at: u32, vk: u16, ch: u16) {
    let r = [
        [1u8, 0, 0, 0].as_slice(),
        &1u32.to_le_bytes(),
        &1u16.to_le_bytes(),
        &vk.to_le_bytes(),
        &vk.to_le_bytes(),
        &ch.to_le_bytes(),
        &0u32.to_le_bytes(),
    ]
    .concat();
    crate::guest::write_bytes(&mut ctx.memory, at, &r);
}

fn queued(ctx: &mut Context, h: u32, n: u32) -> u32 {
    assert!(GetNumberOfConsoleInputEvents(ctx, h, n));
    rd(ctx, n)
}

fn bytes(ctx: &Context, at: u32, len: usize) -> Vec<u8> {
    crate::guest::bytes(&ctx.memory, at, len).unwrap().to_vec()
}

#[test]
fn write_console_input_a() {
    crate::test_util::in_own_process(concat!(module_path!(), "::write_console_input_a"), || {
        let mut ctx = crate::test_util::context();
        crate::kernel32::init_state(0, 0..0);
        let ctx = &mut ctx;
        let (ev, list, count, n) = (0x2000, 0x2100, 0x2400, 0x2404);
        put_mouse(ctx, ev);
        for i in 0..5 {
            put_mouse(ctx, list + i * 20);
        }
        assert!(AllocConsole(ctx));
        let input = GetStdHandle(ctx, IN);

        // test_WriteConsoleInputA's invalid_table (the rows Windows doesn't crash on).
        let rows: [(u32, u32, u32, u32); 9] = [
            (0, 0, 0, ERROR_INVALID_HANDLE),
            (0, 0, 1, ERROR_INVALID_ACCESS),
            (0, ev, 0, ERROR_INVALID_HANDLE),
            (0, ev, 1, ERROR_INVALID_HANDLE),
            (u32::MAX, 0, 0, ERROR_INVALID_HANDLE),
            (u32::MAX, 0, 1, ERROR_INVALID_ACCESS),
            (u32::MAX, ev, 0, ERROR_INVALID_HANDLE),
            (u32::MAX, ev, 1, ERROR_INVALID_HANDLE),
            (input, 0, 1, ERROR_INVALID_ACCESS),
        ];
        for (i, &(h, buf, len, gle)) in rows.iter().enumerate() {
            set_last_error(0xdeadbeef);
            ctx.memory.write::<u32>(count, 0xdeadbeef);
            assert!(!WriteConsoleInputA(ctx, h, buf, len, count), "row {i}");
            assert_eq!(GetLastError(ctx), gle, "row {i}");
        }
        assert!(!WriteConsoleInputA(ctx, input, ev, 1, 0));
        assert_eq!(GetLastError(ctx), ERROR_INVALID_ACCESS);
        assert!(FlushConsoleInputBuffer(ctx, input));

        for (buf, len) in [(0, 0), (ev, 0), (ev, 1)] {
            ctx.memory.write::<u32>(count, 0xdeadbeef);
            assert!(WriteConsoleInputA(ctx, input, buf, len, count));
            assert_eq!(rd(ctx, count), len);
        }
        assert!(FlushConsoleInputBuffer(ctx, input));

        // A lone mouse move behind a queued one replaces it (Windows; todo_wine in Wine).
        assert!(WriteConsoleInputA(ctx, input, ev, 1, count));
        assert_eq!(queued(ctx, input, n), 1);
        assert!(WriteConsoleInputA(ctx, input, ev, 1, count));
        assert_eq!(rd(ctx, count), 1);
        assert_eq!(queued(ctx, input, n), 1);
        assert!(FlushConsoleInputBuffer(ctx, input));

        // Chunks of mouse moves are all queued; a lone one after them merges.
        assert!(WriteConsoleInputA(ctx, input, list, 5, count));
        assert_eq!((rd(ctx, count), queued(ctx, input, n)), (5, 5));
        assert!(WriteConsoleInputA(ctx, input, list, 5, count));
        assert_eq!((rd(ctx, count), queued(ctx, input, n)), (5, 10));
        assert!(WriteConsoleInputA(ctx, input, ev, 1, count));
        assert_eq!((rd(ctx, count), queued(ctx, input, n)), (1, 10));
        assert!(FlushConsoleInputBuffer(ctx, input));

        // Key events are each queued; interleaved mouse and key events too.
        put_key(ctx, ev + 0x40, 0x20, u16::from(b' '));
        assert!(WriteConsoleInputA(ctx, input, ev + 0x40, 1, count));
        assert!(WriteConsoleInputA(ctx, input, ev + 0x40, 1, count));
        assert_eq!(queued(ctx, input, n), 2);
        assert!(FlushConsoleInputBuffer(ctx, input));
        assert!(WriteConsoleInputA(ctx, input, ev, 1, count));
        assert!(WriteConsoleInputA(ctx, input, ev + 0x40, 1, count));
        assert_eq!(queued(ctx, input, n), 2);
        assert!(WriteConsoleInputA(ctx, input, ev, 1, count));
        assert_eq!(queued(ctx, input, n), 3);
        assert!(FreeConsole(ctx));
    });
}

#[test]
fn peek_and_read_console_input() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::peek_and_read_console_input"),
        || {
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let (src, buf, n) = (0x2000, 0x2100, 0x2400);
            for (i, c) in (b'A'..=b'D').enumerate() {
                put_key(ctx, src + i as u32 * 20, u16::from(c), u16::from(c));
            }
            let want = bytes(ctx, src, 80);
            assert!(AllocConsole(ctx));
            let input = GetStdHandle(ctx, IN);

            // test_PeekConsoleInputW
            assert!(FlushConsoleInputBuffer(ctx, input));
            ctx.memory.write::<u32>(n, 7);
            assert!(PeekConsoleInputW(ctx, input, buf, 4, n));
            assert_eq!(rd(ctx, n), 0);
            assert!(WriteConsoleInputW(ctx, input, src, 4, n));
            assert!(PeekConsoleInputW(ctx, input, buf, 4, n));
            assert_eq!(rd(ctx, n), 4);
            assert_eq!(bytes(ctx, buf, 80), want);
            assert_eq!(queued(ctx, input, n), 4);
            crate::guest::write_bytes(&mut ctx.memory, buf, &[0; 80]);
            assert!(ReadConsoleInputW(ctx, input, buf, 4, n));
            assert_eq!(rd(ctx, n), 4);
            assert_eq!(bytes(ctx, buf, 80), want);
            assert_eq!(queued(ctx, input, n), 0);

            // test_PeekConsoleInputA / test_ReadConsoleInputA: ASCII keys round-trip.
            assert!(WriteConsoleInputA(ctx, input, src, 4, n));
            assert!(PeekConsoleInputA(ctx, input, buf, 4, n));
            assert_eq!((rd(ctx, n), bytes(ctx, buf, 80)), (4, want.clone()));
            assert!(ReadConsoleInputA(ctx, input, buf, 4, n));
            assert_eq!((rd(ctx, n), bytes(ctx, buf, 80)), (4, want.clone()));
            assert_eq!(queued(ctx, input, n), 0);

            // test_ReadConsoleInputExW, then the same for ExA.
            for ex in [ReadConsoleInputExW, ReadConsoleInputExA] {
                ctx.memory.write::<u32>(n, 7);
                assert!(ex(ctx, input, buf, 4, n, NOWAIT));
                assert_eq!(rd(ctx, n), 0);
                for (flags, left) in [(0, 0), (NOWAIT, 0), (NOREMOVE, 4), (NOWAIT | NOREMOVE, 4)] {
                    if queued(ctx, input, n) == 0 {
                        assert!(WriteConsoleInputW(ctx, input, src, 4, n));
                    }
                    crate::guest::write_bytes(&mut ctx.memory, buf, &[0; 80]);
                    assert!(ex(ctx, input, buf, 4, n, flags), "flags {flags}");
                    assert_eq!(rd(ctx, n), 4, "flags {flags}");
                    assert_eq!(bytes(ctx, buf, 80), want, "flags {flags}");
                    assert_eq!(queued(ctx, input, n), left, "flags {flags}");
                }
                assert!(FlushConsoleInputBuffer(ctx, input));
            }

            // Unknown flags: conhost's STATUS_INVALID_PARAMETER, count 0.
            ctx.memory.write::<u32>(n, 7);
            assert!(!ReadConsoleInputExW(ctx, input, buf, 4, n, 4));
            assert_eq!(
                (rd(ctx, n), GetLastError(ctx)),
                (0, ERROR_INVALID_PARAMETER)
            );
            assert!(!ReadConsoleInputExW(ctx, input, buf, 4, n, NOWAIT | 4));
            assert_eq!(GetLastError(ctx), ERROR_INVALID_PARAMETER);

            // A screen buffer isn't the input: ERROR_INVALID_HANDLE, count 0.
            let out = GetStdHandle(ctx, OUT);
            ctx.memory.write::<u32>(n, 7);
            assert!(!PeekConsoleInputW(ctx, out, buf, 4, n));
            assert_eq!((rd(ctx, n), GetLastError(ctx)), (0, ERROR_INVALID_HANDLE));
            assert!(FreeConsole(ctx));
        },
    );
}

/// A read past the records queued returns only those; the input handle is unsignalled once the
/// queue is empty (conhost: the input's event is set only while records are queued).
#[test]
fn read_drains_and_unsignals() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::read_drains_and_unsignals"),
        || {
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let (src, buf, n) = (0x2000, 0x2100, 0x2400);
            put_key(ctx, src, 0x41, 0x41);
            put_key(ctx, src + 20, 0x42, 0x42);
            assert!(AllocConsole(ctx));
            let input = GetStdHandle(ctx, IN);
            assert!(WriteConsoleInputW(ctx, input, src, 2, n));
            assert_eq!(
                WaitForSingleObject(ctx, crate::HANDLE::from_raw(input), 0),
                0
            );
            assert!(ReadConsoleInputW(ctx, input, buf, 1, n));
            assert_eq!((rd(ctx, n), queued(ctx, input, n)), (1, 1));
            assert!(ReadConsoleInputW(ctx, input, buf, 8, n));
            assert_eq!((rd(ctx, n), queued(ctx, input, n)), (1, 0));
            assert_eq!(bytes(ctx, buf, 20), bytes(ctx, src + 20, 20));
            assert_eq!(
                WaitForSingleObject(ctx, crate::HANDLE::from_raw(input), 0),
                0x102
            );
            assert!(FreeConsole(ctx));
        },
    );
}
