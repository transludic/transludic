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

fn faked_seen(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(_, _, w, n)| n > 0 && w.contains(what))
}

/// The uChar field (offset 14) of the record at `at`.
fn uchar(ctx: &Context, at: u32) -> u16 {
    ctx.memory.read::<u16>(at + 14)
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
        assert!(!faked_seen("a lone mouse move replaces the queued one"));
        assert!(WriteConsoleInputA(ctx, input, ev, 1, count));
        assert_eq!(rd(ctx, count), 1);
        assert_eq!(queued(ctx, input, n), 1);
        assert!(faked_seen("a lone mouse move replaces the queued one"));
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

/// A key's character crosses code page 437 (GetConsoleCP) both ways: Microsoft's CP437 table
/// (unicode.org Public/MAPPINGS/VENDORS/MICSFT/PC/CP437.TXT) maps 0x82 to U+00E9 and 0xE2 to
/// U+0393. A record written with WriteConsoleInputA gets its whole UnicodeChar from AsciiChar;
/// one read with ReadConsoleInputA/PeekConsoleInputA/ReadConsoleInputExA gets only AsciiChar,
/// the union's low byte, set, its high byte left as the W record had it.
// Wine: dlls/kernelbase/console.c input_records_AtoW (MultiByteToWideChar into UnicodeChar) and
// input_records_WtoA (WideCharToMultiByte into AsciiChar alone).
#[test]
fn key_chars_convert_both_ways() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::key_chars_convert_both_ways"),
        || {
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let (src, buf, n) = (0x2000, 0x2100, 0x2400);
            assert!(AllocConsole(ctx));
            assert_eq!(GetConsoleCP(ctx), 437);
            let input = GetStdHandle(ctx, IN);

            // A -> W: AsciiChar 0x82 (junk in the high byte) becomes U+00E9 whole.
            put_key(ctx, src, 0x45, 0x5582);
            assert!(WriteConsoleInputA(ctx, input, src, 1, n));
            assert!(PeekConsoleInputW(ctx, input, buf, 1, n));
            assert_eq!((rd(ctx, n), uchar(ctx, buf)), (1, 0x00e9));
            assert!(ReadConsoleInputW(ctx, input, buf, 1, n));
            assert_eq!((rd(ctx, n), uchar(ctx, buf)), (1, 0x00e9));

            // W -> A: U+00E9 reads as 0x82; U+0393 as 0xE2 with its high byte, 0x03, kept.
            put_key(ctx, src, 0x45, 0x00e9);
            put_key(ctx, src + 20, 0x47, 0x0393);
            let read_a: [fn(&mut Context, u32, u32, u32, u32) -> bool; 2] =
                [PeekConsoleInputA, ReadConsoleInputA];
            for read in read_a {
                assert!(WriteConsoleInputW(ctx, input, src, 2, n));
                assert!(read(ctx, input, buf, 2, n));
                assert_eq!(rd(ctx, n), 2);
                assert_eq!((uchar(ctx, buf), uchar(ctx, buf + 20)), (0x0082, 0x03e2));
                assert!(FlushConsoleInputBuffer(ctx, input));
            }
            assert!(WriteConsoleInputW(ctx, input, src, 2, n));
            assert!(ReadConsoleInputExA(ctx, input, buf, 2, n, NOWAIT));
            assert_eq!(rd(ctx, n), 2);
            assert_eq!((uchar(ctx, buf), uchar(ctx, buf + 20)), (0x0082, 0x03e2));
            assert_eq!(queued(ctx, input, n), 0);
            assert!(FreeConsole(ctx));
        },
    );
}

/// conhost takes a Ctrl+C key record (processed input on) and a Ctrl+Break one out of the
/// input and raises the control event; here they're queued, logged by faked!.
// Wine: programs/conhost/conhost.c map_to_ctrlevent and write_console_input
#[test]
fn ctrl_key_records_are_reported() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::ctrl_key_records_are_reported"),
        || {
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let (src, n, mode) = (0x2000, 0x2400, 0x2404);
            let what = "Ctrl+C (processed input) or Ctrl+Break key record is queued";
            assert!(AllocConsole(ctx));
            let input = GetStdHandle(ctx, IN);

            // Ctrl+C with processed input off is plain input: no report.
            assert!(GetConsoleMode(ctx, input, mode));
            let processed = rd(ctx, mode);
            assert_ne!(
                processed & 1,
                0,
                "conhost's default input mode is processed"
            );
            assert!(SetConsoleMode(ctx, input, processed & !1));
            put_key(ctx, src, 0x43, 3);
            assert!(WriteConsoleInputA(ctx, input, src, 1, n));
            assert!(WriteConsoleInputW(ctx, input, src, 1, n));
            assert!(!faked_seen(what));
            assert!(SetConsoleMode(ctx, input, processed));

            // An ordinary key: no report.
            put_key(ctx, src, 0x41, u16::from(b'a'));
            assert!(WriteConsoleInputW(ctx, input, src, 1, n));
            assert!(!faked_seen(what));

            // Ctrl+C through WriteConsoleInputA, then WriteConsoleInputW.
            put_key(ctx, src, 0x43, 3);
            assert!(WriteConsoleInputA(ctx, input, src, 1, n));
            assert!(faked_seen(what));
            assert!(WriteConsoleInputW(ctx, input, src, 1, n));
            assert!(FlushConsoleInputBuffer(ctx, input));
            assert!(FreeConsole(ctx));
        },
    );
}

/// Ctrl+Break (uChar 0, VK_CANCEL, LEFT_CTRL_PRESSED alone) is reported whatever the mode.
#[test]
fn ctrl_break_record_is_reported() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::ctrl_break_record_is_reported"),
        || {
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let (src, n) = (0x2000, 0x2400);
            let what = "Ctrl+C (processed input) or Ctrl+Break key record is queued";
            assert!(AllocConsole(ctx));
            let input = GetStdHandle(ctx, IN);
            assert!(SetConsoleMode(ctx, input, 0));
            put_key(ctx, src, 3, 0);
            // dwControlKeyState: RIGHT_CTRL_PRESSED (4) isn't Ctrl+Break to conhost.
            ctx.memory.write::<u32>(src + 16, 4);
            assert!(WriteConsoleInputW(ctx, input, src, 1, n));
            assert!(!faked_seen(what));
            ctx.memory.write::<u32>(src + 16, 8);
            assert!(WriteConsoleInputW(ctx, input, src, 1, n));
            assert!(faked_seen(what));
            assert!(FreeConsole(ctx));
        },
    );
}

/// A read with nothing queued and room for a record returns none at once (Wine's would wait),
/// logged by faked!; a peek (CONSOLE_READ_NOWAIT) isn't reported.
#[test]
fn empty_read_is_reported() {
    crate::test_util::in_own_process(concat!(module_path!(), "::empty_read_is_reported"), || {
        let mut ctx = crate::test_util::context();
        crate::kernel32::init_state(0, 0..0);
        let ctx = &mut ctx;
        let (buf, n) = (0x2100, 0x2400);
        let what = "an empty queue returns no records instead of waiting";
        assert!(AllocConsole(ctx));
        let input = GetStdHandle(ctx, IN);
        assert!(PeekConsoleInputW(ctx, input, buf, 1, n));
        assert!(ReadConsoleInputExW(ctx, input, buf, 1, n, NOWAIT));
        assert!(!faked_seen(what));
        ctx.memory.write::<u32>(n, 7);
        assert!(ReadConsoleInputW(ctx, input, buf, 1, n));
        assert_eq!(rd(ctx, n), 0);
        assert!(faked_seen(what));
        assert!(FreeConsole(ctx));
    });
}

/// A buffer the records can't be written to: FALSE with *count 0.
// Wine: dlls/kernelbase/console.c console_ioctl (a failed ioctl stores 0 in *read).
#[test]
fn bad_buffer_read_counts_zero() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::bad_buffer_read_counts_zero"),
        || {
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let (src, n, bad) = (0x2000, 0x2400, 0x00f0_0000);
            put_key(ctx, src, 0x41, 0x41);
            assert!(AllocConsole(ctx));
            let input = GetStdHandle(ctx, IN);
            assert!(WriteConsoleInputW(ctx, input, src, 1, n));
            for (i, read) in [ReadConsoleInputW, ReadConsoleInputA, PeekConsoleInputW]
                .into_iter()
                .enumerate()
            {
                ctx.memory.write::<u32>(n, 7);
                assert!(!read(ctx, input, bad, 1, n), "read {i}");
                assert_eq!(rd(ctx, n), 0, "read {i}");
            }
            assert!(FreeConsole(ctx));
        },
    );
}
